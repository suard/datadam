//! Connecting, and the server's transaction status. The driver drops the
//! status the server sends after every answer, so the stream is wrapped in
//! one that follows the messages and keeps it.

use std::future::Future;
use std::io;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::task::{Context, Poll, ready};
use std::time::Duration;

use datadam_core::domain::{ConnectionConfig, ConnectionMode, Dialect, EditValue};
use datadam_core::error::DbError;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{CryptoProvider, verify_tls12_signature, verify_tls13_signature};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{ClientConfig, DigitallySignedStruct, RootCertStore, SignatureScheme};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::TcpStream;
use tokio::task::JoinHandle;
use tokio_postgres::config::SslMode;
use tokio_postgres::tls::{ChannelBinding, MakeTlsConnect, NoTls, TlsConnect, TlsStream};
use tokio_postgres::{CancelToken, Client, Config, SimpleQueryMessage};
use tokio_postgres_rustls::MakeRustlsConnect;

use crate::error::{connect_error, db_error};

pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// A setting of our own on the server: the schema the adapter put in the
/// search path, or nothing.
const CHOSEN_SCHEMA: &str = "datadam.chosen_schema";

/// What the server says about the connection's transaction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TxStatus {
    Idle,
    Open,
    /// A statement failed; only a rollback is accepted.
    Failed,
}

/// One connection to the server.
pub struct PgClient {
    client: Client,
    /// Talks to the server for `client`, until that is dropped and it has all
    /// its answers.
    connection: JoinHandle<Result<(), tokio_postgres::Error>>,
    status: Arc<AtomicU8>,
    read_only: bool,
}

/// One row of a catalog query, as text.
pub type TextRow = Vec<Option<String>>;

impl PgClient {
    pub fn driver(&self) -> &Client {
        &self.client
    }

    /// The transaction status now. An error reaches the client before the
    /// status that follows it, so this waits for an answer of its own. That
    /// is allowed in a failed transaction too, and shows the connection works.
    pub async fn status(&self) -> Result<TxStatus, DbError> {
        self.client.check_connection().await.map_err(db_error)?;
        Ok(self.last_status())
    }

    /// The transaction status without asking. Only right when the last
    /// answer was read to its end, so not after an error.
    pub fn last_status(&self) -> TxStatus {
        match self.status.load(Ordering::Acquire) {
            b'T' => TxStatus::Open,
            b'E' => TxStatus::Failed,
            _ => TxStatus::Idle,
        }
    }

    /// Runs statements of our own without looking at what they return.
    pub async fn batch(&self, sql: &str) -> Result<(), DbError> {
        self.client.batch_execute(sql).await.map_err(db_error)
    }

    /// Starts a transaction, read-only on a read-only connection. After its
    /// first query the server lets nothing make it write again. Before that a
    /// `SET TRANSACTION READ WRITE` would, and it is the guard in core that
    /// refuses it, as it does every `SET`.
    pub async fn begin(&self) -> Result<(), DbError> {
        self.batch(if self.read_only {
            "START TRANSACTION READ ONLY"
        } else {
            "START TRANSACTION"
        })
        .await
    }

    /// Sets what the app relies on: how values look as text, that a backslash
    /// in a plain string is just that (the guards in core read it so), and
    /// read-only. The startup options say the same, but a pooler may ignore
    /// those, so this follows on connecting and on every `RESET ALL`.
    pub async fn apply_settings(&self) -> Result<(), DbError> {
        self.batch(
            // Without the last one a big table starts at another row each time,
            // and asking for more rows would give others.
            "SET datestyle TO ISO; SET bytea_output TO hex; SET standard_conforming_strings TO on; \
             SET synchronize_seqscans TO off",
        )
        .await?;
        self.restore_read_only().await
    }

    /// Keeps a read-only connection read-only. Any function can switch the
    /// default for the next transaction off, so this comes before every
    /// statement of the user that starts one. Like [`Self::last_status`],
    /// only right after a complete answer.
    pub async fn restore_read_only(&self) -> Result<(), DbError> {
        if self.read_only && self.last_status() == TxStatus::Idle {
            self.batch("SET default_transaction_read_only = on").await?;
        }
        Ok(())
    }

    /// Has the names in the next statements looked up in `schema`, or without
    /// one in the server's own path. Returns whether that holds from here on;
    /// if not, it is to be asked again before the next statement.
    ///
    /// The server remembers which schema was chosen, next to the path. A
    /// rollback then brings back both or neither, and a path the user set is
    /// told apart from ours. Only `SET`, `RESET` and `SHOW` here: anything
    /// that counts as a query is too early for a `SET TRANSACTION`.
    pub async fn choose_schema(&self, schema: Option<&str>) -> Result<bool, DbError> {
        const SQL: Dialect = Dialect::Postgres;
        if let Some(schema) = schema {
            let name = SQL.quote_ident(schema);
            let mark = SQL.literal(&EditValue::Text(schema.into()));
            self.batch(&format!(
                "SET search_path TO {name}; SET {CHOSEN_SCHEMA} TO {mark}"
            ))
            .await?;
            return Ok(true);
        }
        let shown = self
            .rows(&format!("SHOW {CHOSEN_SCHEMA}; SHOW search_path"))
            .await?;
        let mut shown = shown.into_iter().flatten().map(Option::unwrap_or_default);
        let chosen = shown.next().unwrap_or_default();
        let path = shown.next().unwrap_or_default();
        if chosen.is_empty() {
            return Ok(true);
        }
        // The server shows quotes only where a name needs them.
        if path == chosen || path == SQL.quote_ident(&chosen) {
            self.batch(&format!("RESET search_path; RESET {CHOSEN_SCHEMA}"))
                .await?;
            return Ok(true);
        }
        // The user's own path. In a transaction it may be a SET LOCAL, after
        // which the chosen one comes back.
        if self.last_status() != TxStatus::Idle {
            return Ok(false);
        }
        self.batch(&format!("RESET {CHOSEN_SCHEMA}")).await?;
        Ok(true)
    }

    /// The rows of a query of our own.
    pub async fn rows(&self, sql: &str) -> Result<Vec<TextRow>, DbError> {
        let messages = self.client.simple_query(sql).await.map_err(db_error)?;
        messages
            .iter()
            .filter_map(|m| match m {
                SimpleQueryMessage::Row(row) => Some(row),
                _ => None,
            })
            .map(|row| {
                (0..row.len())
                    .map(|i| Ok(row.try_get(i).map_err(db_error)?.map(str::to_string)))
                    .collect()
            })
            .collect()
    }

    /// Back to the state of a new connection, except that the driver's own
    /// prepared statements stay: `DISCARD ALL` would drop those too, and
    /// then types it has not met fail. Only outside a transaction.
    pub async fn reset(&self) -> Result<(), DbError> {
        self.batch(
            "CLOSE ALL; SET SESSION AUTHORIZATION DEFAULT; RESET ALL; UNLISTEN *; \
             SELECT pg_catalog.pg_advisory_unlock_all(); DISCARD TEMP; DISCARD SEQUENCES",
        )
        .await?;
        self.apply_settings().await?;
        self.deallocate().await
    }

    /// `DEALLOCATE ALL` for the statements prepared with SQL.
    pub async fn deallocate(&self) -> Result<(), DbError> {
        let names = self
            .rows("SELECT name FROM pg_catalog.pg_prepared_statements WHERE from_sql")
            .await?;
        if names.is_empty() {
            return Ok(());
        }
        let sql: String = names
            .iter()
            .flatten()
            .flatten()
            .map(|n| format!("DEALLOCATE {};", Dialect::Postgres.quote_ident(n)))
            .collect();
        self.batch(&sql).await
    }
}

/// Opens a connection with the settings of `cfg`.
pub async fn connect(cfg: &ConnectionConfig) -> Result<PgClient, DbError> {
    tokio::time::timeout(CONNECT_TIMEOUT, connect_with(cfg, driver_config(cfg)))
        .await
        .map_err(|_| {
            DbError::Unreachable(format!(
                "No answer from the server within {} s",
                CONNECT_TIMEOUT.as_secs()
            ))
        })?
}

async fn reach(cfg: &ConnectionConfig) -> io::Result<TcpStream> {
    let tcp = TcpStream::connect((cfg.host.as_str(), cfg.port)).await?;
    tcp.set_nodelay(true)?;
    Ok(tcp)
}

/// Closes a connection whose query is still running. The server only sees that
/// a connection is gone when it has a row to send, so it is told to stop.
pub async fn give_up(client: PgClient, cfg: ConnectionConfig) {
    const AGAIN: Duration = Duration::from_millis(500);
    let PgClient {
        client,
        mut connection,
        ..
    } = client;
    let token = client.cancel_token();
    drop(client);
    let end = async {
        // More than once: the query may not have reached the server yet.
        loop {
            let _ = cancel(&token, &cfg).await;
            if tokio::time::timeout(AGAIN, &mut connection).await.is_ok() {
                return;
            }
        }
    };
    if tokio::time::timeout(CONNECT_TIMEOUT, end).await.is_err() {
        connection.abort();
    }
}

async fn cancel(token: &CancelToken, cfg: &ConnectionConfig) -> Result<(), DbError> {
    let tcp = reach(cfg)
        .await
        .map_err(|e| DbError::Unreachable(e.to_string()))?;
    let sent = if cfg.use_tls {
        let mut tls = MakeRustlsConnect::new(tls_config(cfg.tls_accept_invalid_certs)?);
        let Ok(connect) = MakeTlsConnect::<TcpStream>::make_tls_connect(&mut tls, &cfg.host);
        token.cancel_query_raw(tcp, connect).await
    } else {
        token.cancel_query_raw(tcp, NoTls).await
    };
    sent.map_err(db_error)
}

async fn connect_with(cfg: &ConnectionConfig, mut config: Config) -> Result<PgClient, DbError> {
    let unreachable = |e: io::Error| DbError::Unreachable(format!("{}: {e}", cfg.host));
    let tcp = reach(cfg).await.map_err(unreachable)?;

    let status = Arc::new(AtomicU8::new(b'I'));
    let (client, connection) = if cfg.use_tls {
        let mut tls = MakeRustlsConnect::new(tls_config(cfg.tls_accept_invalid_certs)?);
        let Ok(connect) = MakeTlsConnect::<TcpStream>::make_tls_connect(&mut tls, &cfg.host);
        // Never falls back to plain text.
        config.ssl_mode(SslMode::Require);
        let tls = TrackedTls {
            inner: connect,
            status: status.clone(),
        };
        let (client, connection) = config.connect_raw(tcp, tls).await.map_err(connect_error)?;
        (client, tokio::spawn(connection))
    } else {
        config.ssl_mode(SslMode::Disable);
        let stream = Tracked::new(tcp, status.clone());
        let (client, connection) = config
            .connect_raw(stream, NoTls)
            .await
            .map_err(connect_error)?;
        (client, tokio::spawn(connection))
    };
    let client = PgClient {
        client,
        connection,
        status,
        read_only: cfg.mode == ConnectionMode::ReadOnly,
    };
    // The server only shows a setting of our own once it has been set. Not a
    // startup option: a pooler may ignore those.
    client.batch(&format!("SET {CHOSEN_SCHEMA} TO ''")).await?;
    client.apply_settings().await?;
    Ok(client)
}

fn driver_config(cfg: &ConnectionConfig) -> Config {
    // As startup options, so RESET ALL goes back to them.
    let mut options =
        String::from("-c datestyle=ISO -c bytea_output=hex -c standard_conforming_strings=on");
    if cfg.mode == ConnectionMode::ReadOnly {
        // The server then refuses writes the SQL check might have missed.
        options += " -c default_transaction_read_only=on";
    }
    let mut config = Config::new();
    config
        .user(&cfg.user)
        // An empty one too: the server then says it is wrong.
        .password(&cfg.password)
        .options(options)
        .application_name("datadam");
    // Left out, the server uses the user name.
    if let Some(database) = cfg.database.as_deref().filter(|d| !d.is_empty()) {
        config.dbname(database);
    }
    config
}

fn tls_config(accept_invalid_certs: bool) -> Result<ClientConfig, DbError> {
    #[expect(
        deprecated,
        reason = "only lacks post-quantum algorithms; the alternative needs a C toolchain"
    )]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let builder = ClientConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()
        .map_err(|e| DbError::Other(e.to_string()))?;
    Ok(if accept_invalid_certs {
        builder
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(AcceptAnyCert(provider)))
            .with_no_client_auth()
    } else {
        let roots = RootCertStore {
            roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
        };
        builder.with_root_certificates(roots).with_no_client_auth()
    })
}

/// Accepts any certificate, but still checks that the server holds its key.
#[derive(Debug)]
struct AcceptAnyCert(Arc<CryptoProvider>);

impl ServerCertVerifier for AcceptAnyCert {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(
            message,
            cert,
            dss,
            &self.0.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(
            message,
            cert,
            dss,
            &self.0.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

/// Follows the messages from the server: one byte that says which, four with
/// the length (these four included), and the body.
#[derive(Debug, Default)]
struct Follower {
    header: [u8; 5],
    /// Header bytes read so far.
    filled: usize,
    /// Body bytes still to come.
    body: usize,
}

impl Follower {
    /// Reads on, and returns the last transaction status seen.
    fn read(&mut self, mut bytes: &[u8]) -> Option<u8> {
        const READY_FOR_QUERY: u8 = b'Z';
        let mut status = None;
        while !bytes.is_empty() {
            if self.filled < self.header.len() {
                let n = bytes.len().min(self.header.len() - self.filled);
                self.header[self.filled..self.filled + n].copy_from_slice(&bytes[..n]);
                self.filled += n;
                bytes = &bytes[n..];
                if self.filled == self.header.len() {
                    let [_, len @ ..] = self.header;
                    self.body = (u32::from_be_bytes(len) as usize).saturating_sub(4);
                }
            } else {
                let n = bytes.len().min(self.body);
                if self.header[0] == READY_FOR_QUERY && n > 0 {
                    status = Some(bytes[0]);
                }
                self.body -= n;
                bytes = &bytes[n..];
            }
            if self.filled == self.header.len() && self.body == 0 {
                self.filled = 0;
            }
        }
        status
    }
}

/// A stream from the server that keeps the transaction status.
struct Tracked<S> {
    inner: S,
    follower: Follower,
    status: Arc<AtomicU8>,
}

impl<S> Tracked<S> {
    fn new(inner: S, status: Arc<AtomicU8>) -> Self {
        Self {
            inner,
            follower: Follower::default(),
            status,
        }
    }
}

impl<S: AsyncRead + Unpin> AsyncRead for Tracked<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let before = buf.filled().len();
        ready!(Pin::new(&mut self.inner).poll_read(cx, buf))?;
        if let Some(status) = self.follower.read(&buf.filled()[before..]) {
            self.status.store(status, Ordering::Release);
        }
        Poll::Ready(Ok(()))
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for Tracked<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.inner).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

impl<S: TlsStream + Unpin> TlsStream for Tracked<S> {
    fn channel_binding(&self) -> ChannelBinding {
        self.inner.channel_binding()
    }
}

/// Makes a TLS stream that is followed after decryption.
struct TrackedTls<T> {
    inner: T,
    status: Arc<AtomicU8>,
}

impl<S, T> TlsConnect<S> for TrackedTls<T>
where
    T: TlsConnect<S>,
    T::Future: Send + 'static,
{
    type Stream = Tracked<T::Stream>;
    type Error = T::Error;
    type Future = Pin<Box<dyn Future<Output = Result<Self::Stream, Self::Error>> + Send>>;

    fn connect(self, stream: S) -> Self::Future {
        let connect = self.inner.connect(stream);
        let status = self.status;
        Box::pin(async move { Ok(Tracked::new(connect.await?, status)) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(tag: u8, body: &[u8]) -> Vec<u8> {
        let mut out = vec![tag];
        out.extend((body.len() as u32 + 4).to_be_bytes());
        out.extend(body);
        out
    }

    #[test]
    fn the_status_is_found_however_the_bytes_are_cut() {
        let stream = [
            message(b'1', b""),
            // A body that looks like a status message.
            message(b'D', &message(b'Z', b"E")),
            message(b'Z', b"I"),
            message(b'C', b"BEGIN\0"),
            message(b'Z', b"T"),
        ]
        .concat();
        for size in 1..=stream.len() {
            let mut follower = Follower::default();
            let seen: Vec<u8> = stream
                .chunks(size)
                .filter_map(|c| follower.read(c))
                .collect();
            assert_eq!(seen.last(), Some(&b'T'), "chunks of {size}");
            assert!(!seen.contains(&b'E'), "chunks of {size}");
        }
    }

    /// A server without TLS, or someone in between who says so, gets nothing:
    /// no user name, no password.
    #[tokio::test]
    async fn a_server_that_refuses_tls_is_not_spoken_to_in_plain_text() {
        use std::io::{Read, Write};
        for accept_invalid in [false, true] {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            let server = std::thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                let wait = Some(Duration::from_secs(5));
                stream.set_read_timeout(wait).unwrap();
                let mut request = [0; 8];
                stream.read_exact(&mut request).unwrap();
                stream.write_all(b"N").unwrap();
                let mut rest = [0; 64];
                let n = stream.read(&mut rest).unwrap();
                (request, rest[..n].to_vec())
            });
            let mut cfg = ConnectionConfig::new(datadam_core::domain::DriverKind::Postgres);
            cfg.host = "127.0.0.1".into();
            cfg.port = port;
            cfg.use_tls = true;
            cfg.tls_accept_invalid_certs = accept_invalid;
            let e = connect(&cfg).await.err().expect("refused");
            assert!(matches!(e, DbError::Unreachable(_)), "{e:?}");
            let (request, rest) = server.join().unwrap();
            // The length and the code of a TLS request.
            assert_eq!(request, [0, 0, 0, 8, 0x04, 0xd2, 0x16, 0x2f]);
            assert_eq!(rest, b"", "nothing after the refusal");
        }
    }

    /// A pooler may ignore the startup options, so what has to be there does
    /// not come from them.
    #[test]
    fn the_chosen_schema_is_no_startup_option() {
        let cfg = ConnectionConfig::new(datadam_core::domain::DriverKind::Postgres);
        let config = format!("{:?}", driver_config(&cfg));
        assert!(config.contains("datestyle"), "{config}");
        assert!(!config.contains("chosen_schema"), "{config}");
    }

    /// Without startup options, as behind a pooler, and with a role that has
    /// other defaults. The guards in core read strings the standard way.
    #[tokio::test]
    async fn what_the_app_relies_on_holds_without_startup_options() {
        let var = |name: &str| std::env::var(format!("DATADAM_TEST_PG_{name}")).ok();
        let Some(port) = var("PORT").and_then(|p| p.parse().ok()) else {
            let allowed = std::env::var_os("DATADAM_TEST_NO_SKIP").is_none();
            assert!(allowed, "DATADAM_TEST_PG_PORT not set");
            eprintln!("DATADAM_TEST_PG_PORT not set — test skipped");
            return;
        };
        let mut cfg = ConnectionConfig::new(datadam_core::domain::DriverKind::Postgres);
        cfg.host = var("HOST").unwrap_or_else(|| "127.0.0.1".into());
        cfg.port = port;
        cfg.user = var("USER").unwrap_or_else(|| "postgres".into());
        cfg.password = var("PASSWORD").unwrap_or_default();
        cfg.database = Some(var("DATABASE").unwrap_or_else(|| "postgres".into()));
        let admin = connect(&cfg).await.unwrap();
        let password = Dialect::Postgres.literal(&EditValue::Text(cfg.password.clone()));
        // A role that is there already is of somebody else, and stays as it is.
        let since = std::time::SystemTime::UNIX_EPOCH.elapsed().unwrap();
        let role = format!("dd_odd_{:08x}{:06x}", since.as_secs(), std::process::id());
        admin
            .batch(&format!(
                "CREATE ROLE {role} LOGIN PASSWORD {password};
                 ALTER ROLE {role} SET standard_conforming_strings TO off;
                 ALTER ROLE {role} SET bytea_output TO escape;
                 ALTER ROLE {role} SET datestyle TO 'German, DMY'"
            ))
            .await
            .unwrap();
        cfg.user = role.clone();

        let shown = async |client: &PgClient| {
            let sql = "SHOW standard_conforming_strings; SHOW bytea_output; SHOW datestyle; \
                       SHOW default_transaction_read_only";
            let rows = client.rows(sql).await.unwrap().into_iter();
            rows.flatten().flatten().collect::<Vec<_>>().join(" ")
        };
        for mode in [ConnectionMode::Normal, ConnectionMode::ReadOnly] {
            cfg.mode = mode;
            let mut config = driver_config(&cfg);
            config.options("");
            let client = connect_with(&cfg, config).await.unwrap();
            let read_only = match mode {
                ConnectionMode::ReadOnly => "on",
                _ => "off",
            };
            // The day before the month is the role's own choice for input.
            let right = format!("on hex ISO, DMY {read_only}");
            assert_eq!(shown(&client).await, right, "after connecting");

            client.batch("RESET ALL").await.unwrap();
            let odd = "off escape German, DMY off";
            assert_eq!(shown(&client).await, odd, "the role's own defaults");
            client.reset().await.unwrap();
            assert_eq!(shown(&client).await, right, "after a reset");

            // Typed in a tab, with a string that reads otherwise when off.
            for reset in ["DISCARD ALL", "RESET ALL", "BEGIN; RESET ALL; COMMIT"] {
                let script = format!("{reset}; SELECT 'a\\', '\\xff'::bytea");
                let sets = crate::run::run_sql(
                    &client,
                    &script,
                    None,
                    1,
                    &datadam_core::domain::FirstRows::default(),
                )
                .await;
                let row = &sets.unwrap_or_else(|e| panic!("{reset}: {e}"));
                let row = row.last().unwrap().rows.row(0).unwrap();
                assert_eq!(row[0].to_clipboard(), "a\\", "{reset}");
                assert_eq!(row[1].to_clipboard(), "0xFF", "{reset}");
                client.restore_read_only().await.unwrap();
                assert_eq!(shown(&client).await, right, "{reset}");
            }
        }
        admin.batch(&format!("DROP ROLE {role}")).await.unwrap();
    }

    #[test]
    fn read_only_is_a_startup_option() {
        let options = |mode| {
            let mut cfg = ConnectionConfig::new(datadam_core::domain::DriverKind::Postgres);
            cfg.mode = mode;
            driver_config(&cfg).get_options().unwrap().to_string()
        };
        let read_only = "default_transaction_read_only=on";
        assert!(options(ConnectionMode::ReadOnly).contains(read_only));
        assert!(!options(ConnectionMode::Normal).contains(read_only));
        assert!(!options(ConnectionMode::Cautious).contains(read_only));
    }
}
