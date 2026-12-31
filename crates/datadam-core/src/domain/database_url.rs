//! Reads a database URL, in the many ways people and frameworks write one.

use std::fmt;

use super::DriverKind;

/// What a database URL says about a connection. `None` is what it leaves out.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct ConnectionParts {
    pub driver: Option<DriverKind>,
    pub host: Option<String>,
    pub port: Option<u16>,
    pub user: Option<String>,
    pub password: Option<String>,
    pub database: Option<String>,
    pub use_tls: Option<bool>,
}

/// Leaves the password out, so it can't end up in a log.
impl fmt::Debug for ConnectionParts {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ConnectionParts")
            .field("driver", &self.driver)
            .field("host", &self.host)
            .field("port", &self.port)
            .field("user", &self.user)
            .field("password", &self.password.as_ref().map(|_| "<redacted>"))
            .field("database", &self.database)
            .field("use_tls", &self.use_tls)
            .finish()
    }
}

/// Why a text gave no [`ConnectionParts`]. Never repeats the text, which can
/// hold a password.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotFound {
    NoUrl,
    /// A URL of this kind of database, which Datadam has no driver for.
    Unsupported(&'static str),
}

impl ConnectionParts {
    /// The type of a connection that was `current`. MariaDB is also reached
    /// with `mysql://`, so that does not change it.
    pub fn driver_after(&self, current: DriverKind) -> DriverKind {
        match (self.driver, current) {
            (Some(DriverKind::MySql), DriverKind::MariaDb) | (None, _) => current,
            (Some(driver), _) => driver,
        }
    }

    fn is_empty(&self) -> bool {
        self.host.is_none() && self.user.is_none() && self.database.is_none()
    }

    /// Takes over what a parameter says, unless the URL said it before.
    fn add_parameter(&mut self, key: &str, value: String) {
        if value.is_empty() {
            return;
        }
        match simplified(key).as_str() {
            "user" | "username" => _ = self.user.get_or_insert(value),
            "password" => _ = self.password.get_or_insert(value),
            "dbname" | "database" => _ = self.database.get_or_insert(value),
            // A path is to a socket, which Datadam does not use.
            "host" if !value.starts_with('/') => _ = self.host.get_or_insert(value),
            "port" => self.port = self.port.or(value.parse().ok()),
            "sslmode" | "ssl" | "usessl" | "tls" => {
                // Of two that differ, the safe one counts.
                self.use_tls = self.use_tls.max(asks_tls(&value));
            }
            _ => {}
        }
    }
}

/// Whether a TLS setting turns it on or off. `None`: it leaves that open, as
/// `prefer` does.
fn asks_tls(value: &str) -> Option<bool> {
    match simplified(value).as_str() {
        "require" | "required" | "verifyca" | "verifyfull" | "verifyidentity" | "skipverify"
        | "true" | "1" => Some(true),
        "disable" | "disabled" | "false" | "0" => Some(false),
        _ => None,
    }
}

/// `ssl-mode`, `sslMode` and `sslmode` are the same.
fn simplified(name: &str) -> String {
    let name = name.chars().filter(|c| !matches!(c, '-' | '_'));
    name.collect::<String>().to_ascii_lowercase()
}

/// Finds a URL with a scheme, such as `postgres://`. Nothing else has one, so
/// this is safe for text that is probably something else.
pub fn find_url(text: &str) -> Result<ConnectionParts, NotFound> {
    find(text, parse_url)
}

/// As [`find_url`], but also takes the forms without a scheme. For text that
/// the user says is a database URL.
pub fn find_any(text: &str) -> Result<ConnectionParts, NotFound> {
    find(text, |line| {
        if line.contains("://") {
            return parse_url(line);
        }
        let parts = parse_key_values(line).or_else(|| parse_without_scheme(line));
        let mut parts = parts.ok_or(NotFound::NoUrl)?;
        parts.driver = parts.port.and_then(driver_of_port);
        Ok(parts)
    })
}

/// The first line that `parse` takes, else why there is none.
fn find(
    text: &str,
    parse: impl Fn(&str) -> Result<ConnectionParts, NotFound>,
) -> Result<ConnectionParts, NotFound> {
    let mut reason = NotFound::NoUrl;
    for line in text.lines() {
        match parse(assigned_value(line)) {
            Ok(parts) => return Ok(parts),
            Err(NotFound::NoUrl) => {}
            Err(unsupported) => reason = unsupported,
        }
    }
    Err(reason)
}

fn driver_of_port(port: u16) -> Option<DriverKind> {
    match port {
        5432 => Some(DriverKind::Postgres),
        3306 => Some(DriverKind::MySql),
        _ => None,
    }
}

/// The value in a line such as `export DATABASE_URL="..."`, without its
/// quotes. A line that assigns nothing is a value itself.
fn assigned_value(line: &str) -> &str {
    let line = line.trim();
    let assignment = line.strip_prefix("export ").unwrap_or(line);
    let value = assignment
        .split_once('=')
        .or_else(|| assignment.split_once(": "))
        .filter(|(name, value)| is_variable(name.trim(), unquoted(value)))
        .map_or(line, |(_, value)| value);
    unquoted(value)
}

/// Whether `name` is that of a variable with this value, and not the start of
/// a URL or the `host` of `host=db user=app`.
fn is_variable(name: &str, value: &str) -> bool {
    let is_name = !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || "_.-".contains(c));
    let shouts = !name.contains(char::is_lowercase);
    is_name && (shouts || driver_of_scheme(value.split("://").next().unwrap_or_default()).is_ok())
}

fn unquoted(value: &str) -> &str {
    let value = value.trim();
    let inside = |quote: char| {
        let rest = value.strip_prefix(quote)?;
        rest.rfind(quote).map(|end| &rest[..end])
    };
    ['"', '\'', '`']
        .into_iter()
        .find_map(inside)
        .unwrap_or(value)
}

fn driver_of_scheme(scheme: &str) -> Result<DriverKind, NotFound> {
    let scheme = scheme.to_ascii_lowercase();
    let scheme = scheme.strip_prefix("jdbc:").unwrap_or(&scheme);
    // What follows the plus is the library: `postgresql+psycopg2`.
    match scheme.split('+').next().unwrap_or_default() {
        "postgres" | "postgresql" | "postgis" | "pgsql" => Ok(DriverKind::Postgres),
        "mysql" | "mysql2" => Ok(DriverKind::MySql),
        "mariadb" => Ok(DriverKind::MariaDb),
        "mongodb" => Err(NotFound::Unsupported("MongoDB")),
        "redis" | "rediss" => Err(NotFound::Unsupported("Redis")),
        "sqlite" | "sqlite3" => Err(NotFound::Unsupported("SQLite")),
        "sqlserver" | "mssql" => Err(NotFound::Unsupported("SQL Server")),
        "oracle" => Err(NotFound::Unsupported("Oracle")),
        _ => Err(NotFound::NoUrl),
    }
}

fn parse_url(text: &str) -> Result<ConnectionParts, NotFound> {
    let (scheme, rest) = text.split_once("://").ok_or(NotFound::NoUrl)?;
    let driver = driver_of_scheme(scheme)?;
    let parts = parse_after_scheme(rest).filter(|parts| !parts.is_empty());
    let mut parts = parts.ok_or(NotFound::NoUrl)?;
    parts.driver = Some(driver);
    Ok(parts)
}

/// `app:x@db:5432/shop` or `app:x@tcp(db:3306)/shop`. An email address looks
/// much like it, so there has to be more than a user and a host.
fn parse_without_scheme(text: &str) -> Option<ConnectionParts> {
    if text.contains(char::is_whitespace) {
        return None;
    }
    let parts = parse_after_scheme(text)?;
    let more = parts.password.is_some() || parts.port.is_some() || parts.database.is_some();
    (parts.user.is_some() && parts.host.is_some() && more).then_some(parts)
}

/// `user:password@host:port/database?parameters`, of which all can be left
/// out. `None` when the host can't be one.
fn parse_after_scheme(text: &str) -> Option<ConnectionParts> {
    let (address, query) = split_query(text);
    // A raw `@` in the password comes before the one that ends it.
    let (login, server) = match address.rsplit_once('@') {
        Some((login, server)) => (Some(login), server),
        None => (None, address),
    };
    let end = server.find(['/', '#']).unwrap_or(server.len());
    let (hosts, path) = server.split_at(end);
    let path = path.split('#').next().unwrap_or_default();

    let (host, port) = first_host(hosts.trim())?;
    let (user, password) = login.map_or(("", ""), |l| l.split_once(':').unwrap_or((l, "")));
    let filled = |text: &str| Some(decoded(text)).filter(|t| !t.is_empty());
    let mut parts = ConnectionParts {
        host,
        port,
        user: filled(user),
        password: filled(password),
        database: filled(path.trim().trim_matches('/')),
        ..ConnectionParts::default()
    };
    for (key, value) in parameters(query) {
        parts.add_parameter(key, decoded(value));
    }
    Some(parts)
}

/// Splits off the parameters. A raw `?` can also be in the password: then the
/// `@` that ends it is still to come.
fn split_query(text: &str) -> (&str, &str) {
    let starts_query = |(address, query): &(&str, &str)| {
        let first = query.split(['=', '&']).next().unwrap_or_default();
        let names_user = || parameters(query).any(|(key, _)| simplified(key) == "user");
        !first.contains(['@', '/'])
            && (address.contains('@') || !query.contains('@') || names_user())
    };
    text.match_indices('?')
        .map(|(at, _)| (&text[..at], &text[at + 1..]))
        .find(starts_query)
        .unwrap_or((text, ""))
}

fn parameters(query: &str) -> impl Iterator<Item = (&str, &str)> {
    let query = query.split('#').next().unwrap_or_default();
    query.split('&').filter_map(|pair| pair.split_once('='))
}

/// The first of the hosts, with its port. An empty text has none, which is
/// fine; `None` when this can't be a host.
fn first_host(hosts: &str) -> Option<(Option<String>, Option<u16>)> {
    // How Go writes it.
    let inner = hosts.strip_prefix("tcp(").and_then(|h| h.strip_suffix(')'));
    let first = inner.unwrap_or(hosts).split(',').next()?;
    let (host, port) = if let Some(rest) = first.strip_prefix('[') {
        let (host, port) = rest.split_once(']')?;
        (host, port.strip_prefix(':').unwrap_or(port))
    } else if first.matches(':').count() > 1 {
        // An IPv6 address without brackets has no port.
        (first, "")
    } else {
        first.split_once(':').unwrap_or((first, ""))
    };
    let host = decoded(host);
    if host.starts_with('/') {
        // A path to a socket, which Datadam does not use.
        return Some((None, None));
    }
    if !host
        .chars()
        .all(|c| c.is_alphanumeric() || ".-_:".contains(c))
    {
        return None;
    }
    let port = match port {
        "" => None,
        port => Some(port.parse().ok()?),
    };
    Some((Some(host).filter(|h| !h.is_empty()), port))
}

/// Decodes `%40` and the like. What is not valid encoding stays as it is.
fn decoded(text: &str) -> String {
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text.as_bytes();
    while let Some((&first, after)) = rest.split_first() {
        let digit = |i: usize| after.get(i).and_then(|b| char::from(*b).to_digit(16));
        match (first, digit(0), digit(1)) {
            (b'%', Some(high), Some(low)) => {
                bytes.push((high * 16 + low) as u8);
                rest = &after[2..];
            }
            _ => {
                bytes.push(first);
                rest = after;
            }
        }
    }
    String::from_utf8(bytes).unwrap_or_else(|_| text.to_string())
}

/// `host=db user=app dbname=shop`, as libpq takes it. `None` when it is
/// something else.
fn parse_key_values(text: &str) -> Option<ConnectionParts> {
    let mut parts = ConnectionParts::default();
    let mut rest = text;
    while !rest.is_empty() {
        let (key, after) = rest.split_once('=')?;
        let key = key.trim();
        if key.is_empty() || !key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return None;
        }
        let (value, after) = key_value(after.trim_start());
        parts.add_parameter(key, value);
        rest = after.trim_start();
    }
    (!parts.is_empty()).then_some(parts)
}

/// The value at the start of `text`, and what follows it. Between quotes it can
/// have spaces, and a backslash keeps the character after it.
fn key_value(text: &str) -> (String, &str) {
    let (quoted, text) = match text.strip_prefix('\'') {
        Some(inside) => (true, inside),
        None => (false, text),
    };
    let mut value = String::new();
    let mut chars = text.char_indices();
    while let Some((at, c)) = chars.next() {
        match c {
            '\\' => value.extend(chars.next().map(|(_, c)| c)),
            '\'' if quoted => return (value, &text[at + 1..]),
            c if c.is_whitespace() && !quoted => return (value, &text[at..]),
            c => value.push(c),
        }
    }
    (value, "")
}

#[cfg(test)]
mod tests {
    use super::*;
    use DriverKind::{MariaDb, MySql, Postgres};

    /// `user:password@host:port/database`, with `-` for what is not there.
    fn shown(parts: &ConnectionParts) -> String {
        let or_dash = |part: &Option<String>| part.clone().unwrap_or("-".into());
        format!(
            "{}:{}@{}:{}/{}",
            or_dash(&parts.user),
            or_dash(&parts.password),
            or_dash(&parts.host),
            parts.port.map_or("-".into(), |p| p.to_string()),
            or_dash(&parts.database),
        )
    }

    #[test]
    fn urls_with_a_scheme_are_found() {
        let all = "app:x@db:5433/shop";
        for (text, driver, expected) in [
            ("postgres://app:x@db:5433/shop", Postgres, all),
            ("postgresql://app:x@db:5433/shop", Postgres, all),
            ("POSTGRES://app:x@db:5433/shop", Postgres, all),
            ("  mysql://app:x@db:5433/shop\n", MySql, all),
            ("mariadb://app:x@db:5433/shop/", MariaDb, all),
            // With the library that uses it.
            ("postgresql+psycopg2://app:x@db:5433/shop", Postgres, all),
            ("mysql+pymysql://app:x@db:5433/shop", MySql, all),
            ("mysql2://app:x@db:5433/shop", MySql, all),
            (
                "jdbc:postgresql://db:5433/shop?user=app&password=x",
                Postgres,
                all,
            ),
            (
                "jdbc:mysql://db:5433/shop?user=app@corp&password=x",
                MySql,
                "app@corp:x@db:5433/shop",
            ),
            (
                "jdbc:mariadb://db:5433/shop?user=app&password=x",
                MariaDb,
                all,
            ),
            // From a file with settings.
            ("DATABASE_URL=postgres://app:x@db:5433/shop", Postgres, all),
            (
                "export DATABASE_URL=\"postgres://app:x@db:5433/shop\"",
                Postgres,
                all,
            ),
            ("DB = 'postgres://app:x@db:5433/shop'", Postgres, all),
            ("url: \"postgres://app:x@db:5433/shop\",", Postgres, all),
            (
                "spring.datasource.url=jdbc:mysql://db/shop",
                MySql,
                "-:-@db:-/shop",
            ),
            (
                "# The shop\nDEBUG=1\nDATABASE_URL=postgres://app:x@db:5433/shop\n",
                Postgres,
                all,
            ),
            // With less in it.
            ("postgres://db", Postgres, "-:-@db:-/-"),
            ("postgres://app@db", Postgres, "app:-@db:-/-"),
            ("postgres://app:@db/", Postgres, "app:-@db:-/-"),
            ("postgres:///shop", Postgres, "-:-@-:-/shop"),
            (
                "postgres:///shop?host=db&port=5433",
                Postgres,
                "-:-@db:5433/shop",
            ),
            ("postgres:///shop?host=/var/run", Postgres, "-:-@-:-/shop"),
            (
                "postgres://app@%2Fvar%2Frun/shop",
                Postgres,
                "app:-@-:-/shop",
            ),
            // Other hosts.
            (
                "postgres://app@[::1]:5433/shop",
                Postgres,
                "app:-@::1:5433/shop",
            ),
            (
                "postgres://app@[2001:db8::1]/shop",
                Postgres,
                "app:-@2001:db8::1:-/shop",
            ),
            (
                "postgres://app@one:5433,two:5434/shop",
                Postgres,
                "app:-@one:5433/shop",
            ),
        ] {
            for found in [find_url(text), find_any(text)] {
                let found = found.unwrap_or_else(|e| panic!("{text}: {e:?}"));
                assert_eq!(found.driver, Some(driver), "{text}");
                assert_eq!(shown(&found), expected, "{text}");
            }
        }
    }

    #[test]
    fn a_password_can_have_any_character() {
        for (written, password) in [
            ("p%40ss%2Fw%C3%A9", "p@ss/wé"),
            ("p@ss", "p@ss"),
            ("p:ss", "p:ss"),
            ("p/ss", "p/ss"),
            ("p#ss", "p#ss"),
            ("p?ss", "p?ss"),
            ("p?s=s", "p?s=s"),
            ("p@/#?:s", "p@/#?:s"),
            ("100%", "100%"),
            ("%zz%4", "%zz%4"),
            ("%ff", "%ff"),
            ("a+b", "a+b"),
            ("a b", "a b"),
        ] {
            for query in ["", "?sslmode=require", "?application_name=me@work"] {
                let url = format!("postgres://app:{written}@db:5433/shop{query}");
                let found = find_url(&url).unwrap_or_else(|e| panic!("{url}: {e:?}"));
                assert_eq!(
                    shown(&found),
                    format!("app:{password}@db:5433/shop"),
                    "{url}"
                );
            }
        }
    }

    #[test]
    fn forms_without_a_scheme_are_only_found_when_asked_for() {
        for (text, driver, expected) in [
            ("app:x@db:5432/shop", Some(Postgres), "app:x@db:5432/shop"),
            ("app:x@db:3306/shop", Some(MySql), "app:x@db:3306/shop"),
            ("app:x@db/shop", None, "app:x@db:-/shop"),
            ("DATABASE_URL=app:x@db/shop", None, "app:x@db:-/shop"),
            (
                "app:x@tcp(db:3306)/shop?parseTime=true",
                Some(MySql),
                "app:x@db:3306/shop",
            ),
            (
                "host=db port=5432 user=app password=x dbname=shop",
                Some(Postgres),
                "app:x@db:5432/shop",
            ),
            (
                "host = db user = 'the app' password='it\\'s'",
                None,
                "the app:it's@db:-/-",
            ),
            ("host=/var/run dbname=shop", None, "-:-@-:-/shop"),
        ] {
            let found = find_any(text).unwrap_or_else(|e| panic!("{text}: {e:?}"));
            assert_eq!(found.driver, driver, "{text}");
            assert_eq!(shown(&found), expected, "{text}");
            assert_eq!(find_url(text), Err(NotFound::NoUrl), "{text}");
        }
    }

    #[test]
    fn other_text_is_no_url() {
        for text in [
            "",
            "  \n ",
            "localhost",
            "db.example.com:5432",
            "me@example.com",
            "https://example.com/shop",
            "https://me:x@example.com/shop",
            "git@github.com:me/shop.git",
            "postgres://",
            "postgres://${HOST}/shop",
            "postgres://db:port/shop",
            "postgres://db:99999/shop",
            "SELECT * FROM a WHERE b = 'c'",
            "a = 1",
            "NAME=value",
            "Mail me@example.com/today",
        ] {
            assert_eq!(find_url(text), Err(NotFound::NoUrl), "{text:?}");
            assert_eq!(find_any(text), Err(NotFound::NoUrl), "{text:?}");
        }
    }

    #[test]
    fn a_database_without_a_driver_is_named() {
        for (text, name) in [
            ("mongodb+srv://app:x@db/shop", "MongoDB"),
            ("REDIS_URL=redis://db:6379", "Redis"),
            ("sqlite:///shop.db", "SQLite"),
            ("jdbc:sqlserver://db:1433;user=app", "SQL Server"),
        ] {
            assert_eq!(find_any(text), Err(NotFound::Unsupported(name)), "{text}");
        }
        // Unless one that it has comes after it.
        assert!(find_any("REDIS_URL=redis://db\nDATABASE_URL=mysql://db").is_ok());
    }

    #[test]
    fn tls_follows_the_parameters() {
        for (query, expected) in [
            ("", None),
            ("sslmode=disable", Some(false)),
            ("sslmode=prefer", None),
            ("sslmode=require", Some(true)),
            ("sslmode=verify-ca", Some(true)),
            ("sslmode=verify-full", Some(true)),
            ("ssl-mode=REQUIRED", Some(true)),
            ("sslMode=VERIFY_IDENTITY", Some(true)),
            ("ssl=true", Some(true)),
            ("useSSL=false", Some(false)),
            ("tls=skip-verify", Some(true)),
            ("useSSL=false&sslMode=REQUIRED", Some(true)),
            ("connect_timeout=10&sslmode=require#main", Some(true)),
        ] {
            let found = find_url(&format!("mysql://db/shop?{query}")).unwrap();
            assert_eq!(found.use_tls, expected, "{query}");
        }
    }

    #[test]
    fn mariadb_stays_with_a_mysql_url() {
        let after = |driver, current| {
            let parts = ConnectionParts {
                driver,
                ..ConnectionParts::default()
            };
            parts.driver_after(current)
        };
        assert_eq!(after(Some(MySql), MariaDb), MariaDb);
        assert_eq!(after(Some(MySql), Postgres), MySql);
        assert_eq!(after(Some(MariaDb), MySql), MariaDb);
        assert_eq!(after(Some(Postgres), MariaDb), Postgres);
        assert_eq!(after(None, Postgres), Postgres);
    }

    #[test]
    fn the_password_is_not_in_debug_output() {
        let found = find_url("postgres://app:hunter2@db/shop");
        assert!(!format!("{found:?}").contains("hunter2"));
    }
}
