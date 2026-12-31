//! Reads a database URL, in the many ways people and frameworks write one.
//!
//! What is found is exactly what the URL says. When it can be read in more than one
//! way nothing is found: a guess could send a password to another server.

use std::fmt;
use std::net::Ipv6Addr;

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
    pub tls: Option<Tls>,
}

/// What a URL says about TLS. Of two settings that differ the last one here
/// counts, so the safe one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Tls {
    /// `prefer` and the like: other programs try it first, and go on without.
    Open,
    NotUnderstood,
    Off,
    On,
    /// On, and the certificate of the server has to be right.
    Checked,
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
            .field("tls", &self.tls)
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
    SeveralUrls,
    /// It has none, or a socket.
    NoHost,
    /// More than one part can be the host, or none can.
    UnclearHost,
    /// It says this more than once, and not the same.
    MoreThanOne(&'static str),
    PortInHost,
    BadPort,
    /// It has something like `${HOST}` in it.
    Template,
    /// `host=db;port=5432`, as other programs write it.
    Semicolons,
    /// Something after the host that can't be only the database.
    UnclearDatabase,
    /// Not a URL that Datadam can read, but there is a password in it, and it was
    /// for a field that is saved in a file.
    HasPassword,
}

impl fmt::Display for NotFound {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NoUrl => "No database URL on the clipboard",
            Self::Unsupported(name) => return write!(f, "Datadam can't connect to {name}"),
            Self::SeveralUrls => "There is more than one database URL. Copy only one",
            Self::NoHost => "This URL has no host. Datadam does not use sockets",
            Self::UnclearHost => {
                "It is not clear what the host is in this URL. In a password, write @ as %40, \
                 / as %2F, # as %23 and ? as %3F"
            }
            Self::MoreThanOne(what) => return write!(f, "This URL has more than one {what}"),
            Self::PortInHost => "There is a port in host=. Write it as port=",
            Self::BadPort => "The port in this URL is not a number from 1 to 65535",
            Self::Template => "This URL is a template: a part such as ${HOST} is not filled in yet",
            Self::Semicolons => "Datadam can't read settings with ; between them",
            Self::UnclearDatabase => "It is not clear what the database is in this URL",
            Self::HasPassword => {
                "This looks like a URL with a password. It is not put in this field, which is \
                 saved in a file"
            }
        })
    }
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

    fn add_all(&mut self, parameters: &[(String, String)]) -> Result<(), NotFound> {
        for (key, value) in parameters {
            self.add_parameter(key, value.clone())?;
        }
        let checks = parameters
            .iter()
            .any(|(key, value)| checks_server(key, value));
        if checks && self.tls != Some(Tls::Off) {
            self.tls = Some(Tls::Checked);
        }
        Ok(())
    }

    fn add_parameter(&mut self, key: &str, value: String) -> Result<(), NotFound> {
        let key = simplified(key);
        let is_password = matches!(key.as_str(), "password" | "passwd" | "pwd" | "pass");
        if value.is_empty() && is_known(&key) && !is_password {
            return Ok(());
        }
        match key.as_str() {
            "user" | "username" => only(&mut self.user, value, "user")?,
            _ if is_password => only(&mut self.password, value, "password")?,
            "dbname" | "database" | "db" => only(&mut self.database, value, "database")?,
            // A path or an `@` is to a socket.
            "socket" | "unixsocket" => return Err(NotFound::NoHost),
            "host" | "hostaddr" if value.starts_with(['/', '@']) => return Err(NotFound::NoHost),
            "host" | "hostaddr" => only(&mut self.host, only_a_host(&value)?, "host")?,
            "port" if value.contains(',') => return Err(NotFound::MoreThanOne("port")),
            "port" => only(&mut self.port, port_number(&value)?, "port")?,
            _ => self.tls = self.tls.max(tls_setting(&key, &value)),
        }
        Ok(())
    }
}

/// Fills in a part, which can't be something else already.
fn only<T: PartialEq>(part: &mut Option<T>, value: T, name: &'static str) -> Result<(), NotFound> {
    match part {
        Some(before) if *before != value => Err(NotFound::MoreThanOne(name)),
        _ => {
            *part = Some(value);
            Ok(())
        }
    }
}

/// Parameters that are read, or in which an `@` is nothing special. By their
/// [`simplified`] name.
fn is_known(key: &str) -> bool {
    matches!(
        key,
        "user"
            | "username"
            | "password"
            | "passwd"
            | "pwd"
            | "pass"
            | "dbname"
            | "database"
            | "db"
            | "host"
            | "hostaddr"
            | "port"
            | "applicationname"
    )
}

/// The value of `host=`, which has a parameter of its own for the port.
fn only_a_host(value: &str) -> Result<String, NotFound> {
    if value.contains(',') {
        return Err(NotFound::MoreThanOne("host"));
    }
    let bare = value.strip_prefix('[').and_then(|v| v.strip_suffix(']'));
    if is_ipv6(bare.unwrap_or(value)) {
        return Ok(bare.unwrap_or(value).into());
    }
    match value.split_once(':') {
        Some((host, _)) if is_name(host) => Err(NotFound::PortInHost),
        None if is_name(value) => Ok(value.into()),
        _ => Err(NotFound::UnclearHost),
    }
}

fn port_number(text: &str) -> Result<u16, NotFound> {
    let port = text.parse().ok().filter(|port| *port != 0);
    port.ok_or(NotFound::BadPort)
}

/// Whether this can be the name of a computer, or an IPv4 address.
fn is_name(host: &str) -> bool {
    let allowed = |c: char| c.is_alphanumeric() || ".-_".contains(c);
    !host.is_empty() && host.chars().all(allowed)
}

fn is_ipv6(host: &str) -> bool {
    // After the `%` is the network card.
    let (address, card) = host.split_once('%').unwrap_or((host, "0"));
    is_name(card) && address.parse::<Ipv6Addr>().is_ok()
}

/// What a parameter with this [`simplified`] name says about TLS, if anything.
fn tls_setting(key: &str, value: &str) -> Option<Tls> {
    let value = simplified(value);
    let on = matches!(value.as_str(), "true" | "1" | "on" | "yes");
    let off = matches!(value.as_str(), "false" | "0" | "off" | "no");
    Some(match key {
        // These say nothing about whether it is used.
        "verifyservercertificate" | "trustservercertificate" => return None,
        "requiressl" if off => Tls::Open,
        // As `?ssl`.
        "ssl" | "usessl" | "requiressl" if value.is_empty() => Tls::On,
        "sslmode" | "ssl" | "usessl" | "requiressl" | "tls" | "usetls" | "encrypt"
        | "sslaccept" => match value.as_str() {
            _ if on => Tls::On,
            _ if off => Tls::Off,
            "disable" | "disabled" | "none" => Tls::Off,
            "require" | "required" | "skipverify" | "acceptinvalidcerts" => Tls::On,
            "verifyca" | "verifyfull" | "verifyidentity" | "strict" => Tls::Checked,
            "prefer" | "preferred" | "allow" => Tls::Open,
            // `{"rejectUnauthorized":true}`, as Node takes it.
            json if json.starts_with('{') => match json.split_once("rejectunauthorized") {
                Some((_, rest)) if !rest.contains("false") => Tls::Checked,
                _ => Tls::On,
            },
            _ => Tls::NotUnderstood,
        },
        // The last one only works with TLS.
        "secure" | "channelbinding" => Tls::NotUnderstood,
        key if key.contains("ssl") || key.contains("tls") => Tls::NotUnderstood,
        _ => return None,
    })
}

/// Whether this parameter asks to check the certificate of the server. That is
/// about how TLS is used, and does not turn it on when something turns it off.
fn checks_server(key: &str, value: &str) -> bool {
    match simplified(key).as_str() {
        "sslrootcert" | "sslca" | "sslcapath" => !value.is_empty(),
        "verifyservercertificate" => matches!(simplified(value).as_str(), "true" | "1"),
        "trustservercertificate" => matches!(simplified(value).as_str(), "false" | "0"),
        _ => false,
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
    only_one(text.lines().map(|line| parse_url(assigned_value(line))))
}

/// As [`find_url`], but also takes the forms without a scheme. For text that
/// the user says is a database URL.
pub fn find_any(text: &str) -> Result<ConnectionParts, NotFound> {
    let found = find_url(text);
    if found != Err(NotFound::NoUrl) || text.contains("://") {
        return found;
    }
    let with_driver = |parts: ConnectionParts| ConnectionParts {
        driver: parts.port.and_then(driver_of_port),
        ..parts
    };
    if let Some(parts) = parse_key_values(assigned_value(text)) {
        return parts.map(with_driver);
    }
    let lines = text.lines().map(assigned_value);
    only_one(lines.map(|line| {
        if has_semicolons(line) {
            return Err(NotFound::Semicolons);
        }
        parse_without_scheme(line).map(with_driver)
    }))
}

/// The only URL in some lines, else why there is none. The same one twice is
/// still one.
fn only_one(
    lines: impl Iterator<Item = Result<ConnectionParts, NotFound>>,
) -> Result<ConnectionParts, NotFound> {
    let mut only = None;
    let mut reason = NotFound::NoUrl;
    for line in lines {
        match (line, &only) {
            (Err(NotFound::NoUrl), _) => {}
            (Err(unsupported @ NotFound::Unsupported(_)), _) => reason = unsupported,
            (line, None) => only = Some(line),
            (line, Some(first)) if line == *first && line.is_ok() => {}
            _ => return Err(NotFound::SeveralUrls),
        }
    }
    only.unwrap_or(Err(reason))
}

/// Whether this text has a password in it, as far as can be seen. For text that
/// is about to go where a password must not be: better once too often.
pub fn shows_password(text: &str) -> bool {
    // `app:x@db`: something between a colon and the `@` that ends it.
    let login = |text: &str| {
        let (before, server) = text.rsplit_once('@').unwrap_or_default();
        let password = before.split_once(':').unwrap_or_default().1;
        !password.is_empty() && !server.is_empty()
    };
    let named = |line: &str| {
        line.match_indices('=').any(|(at, _)| {
            let name = line[..at].trim_end();
            let is_part = |c: char| !c.is_alphanumeric() && !matches!(c, '-' | '_');
            let name = name.rsplit(is_part).next().unwrap_or_default();
            let name = simplified(name);
            let is_password = ["password", "passwd", "pwd"]
                .iter()
                .any(|p| name.ends_with(p));
            let value = line[at + 1..].trim_start();
            is_password && !value.is_empty() && !value.starts_with('&')
        })
    };
    text.lines().any(|line| {
        // Behind a scheme a password can have spaces.
        let of_url = line.split_once("://").is_some_and(|(_, rest)| login(rest));
        of_url || named(line) || line.split_whitespace().any(login)
    })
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
        // Not one in the comment after it, nor one in the password.
        let ends = |at: &usize| {
            let after = rest[at + quote.len_utf8()..].chars().next();
            after.is_none_or(|c| c.is_whitespace() || ",;)}]".contains(c))
        };
        let mut quotes = rest.match_indices(quote).map(|(at, _)| at);
        quotes.find(ends).map(|end| &rest[..end])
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
    if rest.trim().is_empty() {
        return Err(NotFound::NoUrl);
    }
    let mut parts = parse_after_scheme(rest)?;
    parts.driver = Some(driver);
    Ok(parts)
}

/// `app:x@db:5432/shop` or `app:x@tcp(db:3306)/shop`. An email address looks
/// much like it, so there has to be more than a user and a host.
fn parse_without_scheme(text: &str) -> Result<ConnectionParts, NotFound> {
    let parts = parse_after_scheme(text);
    let is_one = match &parts {
        Ok(parts) => {
            let more = parts.password.is_some() || parts.port.is_some() || parts.database.is_some();
            let sentence = text.split_whitespace().nth(1);
            parts.user.is_some() && more && sentence.is_none_or(starts_comment)
        }
        // Else it can be anything.
        Err(_) => !text.contains(char::is_whitespace) && shows_password(text),
    };
    if is_one { parts } else { Err(NotFound::NoUrl) }
}

/// `user:password@host:port/database?parameters`, of which all but the host can
/// be left out.
fn parse_after_scheme(text: &str) -> Result<ConnectionParts, NotFound> {
    // What a template still has to fill in. Between the brackets can be spaces.
    if ["${", "$(", "{{"].iter().any(|sign| text.contains(sign)) {
        return Err(NotFound::Template);
    }
    let text = without_comment(text)?;
    let (login, server, after) = split_address(text)?;
    let mut parts = ConnectionParts::default();
    match server {
        Server::One(host, port) => (parts.host, parts.port) = (Some(host), port),
        Server::None => {}
        Server::Several => return Err(NotFound::MoreThanOne("host")),
        Server::NotOne => return Err(NotFound::UnclearHost),
    }
    if let Some(login) = login {
        let (user, password) = match login.split_once(':') {
            Some((user, password)) => (user, Some(decoded(password))),
            None => (login, None),
        };
        parts.user = Some(decoded(user)).filter(|user| !user.is_empty());
        parts.password = password;
    }
    let (after, fragment) = after.split_once('#').unwrap_or((after, ""));
    let (path, query) = after.split_once('?').unwrap_or((after, ""));
    let database = path.trim_matches('/');
    if database.contains([';', '&', '=']) {
        return Err(NotFound::UnclearDatabase);
    }
    parts.database = Some(decoded(database)).filter(|name| !name.is_empty());
    let said: Vec<_> = parameters(query).map(|(k, v)| (k, decoded(v))).collect();
    parts.add_all(&said)?;
    let last = parameters(query).last();
    if !fragment.is_empty() && last.is_some_and(|(key, _)| simplified(&key) == "password") {
        // The `#` can be a part of the password.
        return Err(NotFound::UnclearHost);
    }
    if parts.host.is_none() {
        return Err(NotFound::NoHost);
    }
    Ok(parts)
}

/// White space ends a URL. After it can be a comment, which is not read, but not
/// the rest of a password.
fn without_comment(text: &str) -> Result<&str, NotFound> {
    let text = text.trim();
    let end = text.find(char::is_whitespace).unwrap_or(text.len());
    let (url, rest) = text.split_at(end);
    let rest = rest.trim_start();
    if names_url(url) {
        return Err(NotFound::SeveralUrls);
    }
    // A `#` right behind the database starts one too.
    let in_comment = url.split_once('#').is_some_and(|(before, _)| {
        let server = before.rsplit_once('@').map(|(_, server)| server);
        server.is_some_and(|server| server.contains('/'))
    });
    if in_comment || rest.split_whitespace().next().is_some_and(starts_comment) {
        return Ok(url);
    }
    match rest {
        rest if names_url(rest) => Err(NotFound::SeveralUrls),
        rest if rest.contains('@') => Err(NotFound::UnclearHost),
        _ => Ok(url),
    }
}

fn starts_comment(word: &str) -> bool {
    word.starts_with('#') || word == "//" || word == "--"
}

/// Whether there is a database URL somewhere in this text.
fn names_url(text: &str) -> bool {
    text.match_indices("://").any(|(at, _)| {
        let is_other = |c: char| !c.is_ascii_alphanumeric() && c != '+';
        let scheme = text[..at].rsplit(is_other).next().unwrap_or_default();
        driver_of_scheme(scheme).is_ok()
    })
}

/// What stands where the server has to be.
enum Server {
    One(String, Option<u16>),
    Several,
    /// Nothing, or a socket.
    None,
    /// Something that is not a server.
    NotOne,
}

/// The login, the server and what comes after them.
///
/// The address ends at the first `/`, `?` or `#`, and the last `@` in it ends the
/// login. A password that has one of those signs as it is breaks that rule, and is
/// only taken when the text can't be read in another way.
fn split_address(text: &str) -> Result<(Option<&str>, Server, &str), NotFound> {
    let end_from = |from: usize| {
        let end = text[from..].find(['/', '?', '#']);
        end.map_or(text.len(), |end| from + end)
    };
    let head_end = end_from(0);
    let head = &text[..head_end];
    let mut start = head.rfind('@').map_or(0, |at| at + 1);
    if text[start..].starts_with("unix(") {
        return Err(NotFound::NoHost);
    }
    let mut server = read_server(&head[start..]);
    if matches!(server, Server::NotOne) {
        (start, server) = after_raw_password(text, head)?;
    }
    let end = end_from(start);
    for (at, _) in text[end..].match_indices('@') {
        let at = end + at + 1;
        let other = read_server(&text[at..end_from(at)]);
        if matches!(other, Server::One(..) | Server::Several) && !is_no_login(text, end, at) {
            return Err(NotFound::UnclearHost);
        }
    }
    let login = start.checked_sub(1).map(|at| &text[..at]);
    Ok((login, server, &text[end..]))
}

/// Finds the server after a password with a raw `/`, `?` or `#`, such as in
/// `app:p/ss@db`. `head` is what comes before that sign, and is no server.
fn after_raw_password(text: &str, head: &str) -> Result<(usize, Server), NotFound> {
    let unclear = NotFound::UnclearHost;
    // With an `@` there is a login already, and the host after it is wrong. Without
    // a user this can be a wrong host.
    let (user, password) = head.split_once(':').ok_or(unclear)?;
    if user.is_empty() || !is_plain(user) || head.contains('@') || password.contains(',') {
        return Err(unclear);
    }
    // `db!:5432/shop` is a host that is wrong.
    if password.bytes().all(|b| b.is_ascii_digit()) {
        return Err(unclear);
    }
    let candidates = text.match_indices('@').map(|(at, _)| at + 1);
    let mut servers = candidates.map(|start| {
        let end = text[start..].find(['/', '?', '#']);
        let end = end.map_or(text.len(), |end| start + end);
        (start, read_server(&text[start..end]))
    });
    let (start, server) = servers
        .find(|(_, server)| !matches!(server, Server::NotOne))
        .ok_or(unclear)?;
    // An `@` in a parameter never ends a password.
    let has_parameter = text[..start].match_indices(['?', '&']).any(|(at, _)| {
        let name = text[at + 1..start].split_once('=').unwrap_or_default().0;
        is_name(&decoded(name))
    });
    if has_parameter {
        return Err(unclear);
    }
    Ok((start, server))
}

/// Whether a user name can be this, as it is.
fn is_plain(user: &str) -> bool {
    let allowed = |c: char| c.is_alphanumeric() || "._-%+$~".contains(c);
    user.chars().all(allowed)
}

/// Whether the text before the `@` that ends at `at` is sure to be no login, while
/// the address ended at `end`: it is in a parameter or after a `#`.
fn is_no_login(text: &str, end: usize, at: usize) -> bool {
    let has_path = text[end..].starts_with('/');
    // Without a `/` or a port after it, it is like the end of an email address.
    let bare = !text[at..].contains(['/', ':']);
    let before = &text[end..at];
    if before.contains('#') {
        return has_path && bare;
    }
    let Some((_, query)) = before.split_once('?') else {
        return false;
    };
    let pair = query.rsplit('&').next().unwrap_or_default();
    let Some((key, _)) = pair.split_once('=') else {
        return false;
    };
    is_known(&simplified(&decoded(key))) || (has_path && bare)
}

/// The names are decoded, the values are not.
fn parameters(query: &str) -> impl Iterator<Item = (String, &str)> {
    query.split('&').filter_map(|pair| {
        if let Some((name, value)) = pair.split_once('=') {
            return Some((decoded(name), value));
        }
        // `?ssl` is the only one that says something without a value.
        let name = decoded(pair);
        let flag = matches!(simplified(&name).as_str(), "ssl" | "usessl" | "requiressl");
        flag.then_some((name, ""))
    })
}

fn read_server(text: &str) -> Server {
    // How Go writes it.
    let inner = text.strip_prefix("tcp(").and_then(|h| h.strip_suffix(')'));
    let text = inner.unwrap_or(text);
    if text.contains(',') {
        let one = |part| matches!(read_server(part), Server::One(..));
        let brackets = text.strip_prefix('[').and_then(|t| t.strip_suffix(']'));
        let mut parts = brackets.unwrap_or(text).split(',');
        return if parts.all(one) || text.split(',').all(one) {
            Server::Several
        } else {
            Server::NotOne
        };
    }
    let in_brackets = text.strip_prefix('[').and_then(|t| t.split_once(']'));
    let (host, port) = match in_brackets {
        Some((host, "")) => (host, ""),
        Some((host, port)) => match port.strip_prefix(':') {
            Some(port) => (host, port),
            None => return Server::NotOne,
        },
        None => text.split_once(':').unwrap_or((text, "")),
    };
    let port = match port {
        "" => None,
        port => match port_number(port) {
            Ok(port) => Some(port),
            Err(_) => return Server::NotOne,
        },
    };
    let host = decoded(host);
    let is_host = match in_brackets {
        Some(_) => is_ipv6(&host),
        None => is_name(&host),
    };
    match host {
        host if is_host => Server::One(host, port),
        host if (host.is_empty() && in_brackets.is_none()) || host.starts_with('/') => Server::None,
        _ => Server::NotOne,
    }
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

/// `host=db user=app dbname=shop`, as libpq takes it, also over more lines.
/// `None` when it is something else.
fn parse_key_values(text: &str) -> Option<Result<ConnectionParts, NotFound>> {
    if has_semicolons(text) {
        return Some(Err(NotFound::Semicolons));
    }
    let mut pairs = Vec::new();
    let mut rest = text.trim_start();
    while !rest.is_empty() {
        let (key, after) = rest.split_once('=')?;
        let key = key.trim();
        if key.is_empty() || !key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return None;
        }
        let (value, after) = key_value(after.trim_start());
        pairs.push((key.to_string(), value));
        rest = after.trim_start();
    }
    let is_known = |(key, _): &(String, String)| {
        let key = simplified(key);
        key != "port" && is_known(&key)
    };
    if !pairs.iter().any(is_known) {
        return None;
    }
    let mut parts = ConnectionParts::default();
    if let Err(reason) = parts.add_all(&pairs) {
        return Some(Err(reason));
    }
    Some(match parts.host {
        Some(_) => Ok(parts),
        None => Err(NotFound::NoHost),
    })
}

/// `Server=db;Port=5432;Pwd=x`.
fn has_semicolons(text: &str) -> bool {
    let mut names = Vec::new();
    for pair in text.trim().trim_end_matches(';').split(';') {
        let Some((name, value)) = pair.split_once('=') else {
            return false;
        };
        // With more in it, the `;` is a part of a value.
        if value.contains('=') && names.is_empty() {
            return false;
        }
        names.push(simplified(name.trim()));
    }
    let of_server = |name: &String| matches!(name.as_str(), "host" | "server" | "data source");
    names.len() > 1 && names.iter().any(of_server)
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
            // An empty password is not the same as none.
            ("postgres://app:@db/", Postgres, "app:@db:-/-"),
            (
                "postgres:///shop?host=db&port=5433",
                Postgres,
                "-:-@db:5433/shop",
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
            ("p/s#s?", "p/s#s?"),
            ("p%3Fs=s", "p?s=s"),
            ("100%", "100%"),
            ("%zz%4", "%zz%4"),
            ("%ff", "%ff"),
            ("a+b", "a+b"),
            ("a%20b", "a b"),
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
            (
                "host=db\nuser=app\npassword=x\ndbname=shop\n",
                None,
                "app:x@db:-/shop",
            ),
            ("app:x@db/shop # the old one", None, "app:x@db:-/shop"),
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
            "SELECT * FROM a WHERE b = 'c'",
            "a = 1",
            "NAME=value",
            "Mail me@example.com/today",
        ] {
            assert_eq!(find_url(text), Err(NotFound::NoUrl), "{text:?}");
            assert_eq!(find_any(text), Err(NotFound::NoUrl), "{text:?}");
        }
    }

    fn why_not(text: &str) -> NotFound {
        let found = find_any(text);
        found.map(|parts| shown(&parts)).expect_err(text)
    }

    #[test]
    fn an_at_sign_after_the_address_never_moves_the_host() {
        for (text, expected) in [
            (
                "DATABASE_URL=postgres://a:2@test/x # was postgres://b:3@prod/y",
                "a:2@test:-/x",
            ),
            ("postgres://a:2@test/x\t// b:3@prod/y", "a:2@test:-/x"),
            ("postgres://a:2@test/x#was b:3@prod/y", "a:2@test:-/x"),
            (
                "DATABASE_URL=\"postgres://a:2@test/x\" # \"b:3@prod\"",
                "a:2@test:-/x",
            ),
            (
                "postgres://prod/shop?application_name=me@test",
                "-:-@prod:-/shop",
            ),
            ("postgres://prod/shop?email=me@test", "-:-@prod:-/shop"),
            ("postgres://prod/shop#me@test", "-:-@prod:-/shop"),
            (
                "jdbc:postgresql://prod:5432/shop?password=p@ss",
                "-:p@ss@prod:5432/shop",
            ),
            ("postgres://prod?%70assword=p@ss", "-:p@ss@prod:-/-"),
            (
                "postgres://prod/shop?password=p@ss&user=app",
                "app:p@ss@prod:-/shop",
            ),
            (
                "postgres://app:p/s@s@db:5433/shop?application_name=me@work",
                "app:p/s@s@db:5433/shop",
            ),
        ] {
            let found = find_any(text).unwrap_or_else(|e| panic!("{text}: {e:?}"));
            assert_eq!(shown(&found), expected, "{text}");
        }
    }

    #[test]
    fn nothing_is_found_when_the_host_is_unclear() {
        for text in [
            // The password can be `12/x`, or the host `app` with port 12.
            "postgres://app:12/x@db/shop",
            "postgres://app:12#x@db/shop",
            "postgres://app:12?x@db/shop",
            "postgres://app:12?x=3@db/shop",
            "postgres://app:/x@db/shop",
            "postgres://app:p@ss/x@db/shop",
            "postgres://app:p@ss?x=1@db/shop",
            "postgres://app:p@/x@db/shop",
            // White space ends the URL.
            "postgres://app:12 3@db:5433/shop",
            "postgres://app:p@ss word@db/shop",
            // The host is wrong, so the `@` after it says nothing.
            "postgres://db!x/shop?password=p@ss",
            "postgres://db!x:5432/shop?password=p@ss",
            "postgres://app:x@db!/shop?email=me@test",
            "postgres://db:port/shop",
            "postgres://db:port/shop?email=me@test",
            "postgres://db:99999/shop",
            "postgres://db:0/shop",
            // Without brackets the last part can be the port.
            "postgres://fe80::1:5432/shop",
            "postgres://[db]/shop",
            "postgres://db/shop?host=a!b",
            // The rest of the password can be after the `#`.
            "postgres://db/shop?password=p#ss",
            "postgres://db/shop?%70assword=p#ss",
            "postgres://db!x:y/shop?%70assword=p@ss",
            "postgres://db:port/shop?%70assword=p@ss",
        ] {
            assert_eq!(why_not(text), NotFound::UnclearHost, "{text}");
        }
    }

    #[test]
    fn a_template_is_no_url_yet() {
        for text in [
            "postgres://${HOST}/shop",
            "postgres://app:x@${HOST}/shop?email=me@test",
            "postgres://db:${PORT}/me@test",
            "postgres://${USER}:${PASSWORD}@db/shop",
            "postgres://app:{{ password }}@db/shop",
            "postgres://app:$(PASSWORD)@db/shop",
        ] {
            assert_eq!(why_not(text), NotFound::Template, "{text}");
        }
    }

    #[test]
    fn a_url_without_a_host_says_so() {
        for text in [
            "postgres:///shop",
            "postgres://app:pw@/shop",
            "postgres://app:pw@:5433/shop",
            "postgres://app:pw@/shop?email=me@test",
            "postgres:///shop?user=me@test",
            "postgres:///shop?host=/var/run",
            "postgres://app@localhost/shop?host=/var/run",
            "postgres://app@%2Fvar%2Frun/shop",
            "mysql://app@localhost/shop?unix_socket=/tmp/my.sock",
            "app:x@unix(/tmp/my.sock)/shop",
            "host=/var/run dbname=shop",
            "dbname=shop user=app",
        ] {
            assert_eq!(why_not(text), NotFound::NoHost, "{text}");
        }
    }

    #[test]
    fn what_a_url_says_twice_has_to_be_the_same() {
        let same = "postgres://app:x@db:5433/shop?host=db&port=5433&user=app&password=x";
        assert!(find_url(same).is_ok());
        for (text, what) in [
            ("postgres://app@one:5433,two:5434/shop", "host"),
            ("jdbc:mysql://[one:1,two:2]/shop", "host"),
            ("postgres:///shop?host=one,two", "host"),
            ("postgres://one/shop?host=two", "host"),
            ("postgres://one/shop?%68ost=two", "host"),
            ("host=one hostaddr=10.0.0.1", "host"),
            ("postgres://db:1/shop?port=2", "port"),
            ("host=db port=1,2", "port"),
            ("postgres://app@db/shop?user=bob", "user"),
            ("postgres://app:x@db/shop?password=y", "password"),
            ("postgres://db/shop?dbname=stock", "database"),
        ] {
            assert_eq!(why_not(text), NotFound::MoreThanOne(what), "{text}");
        }
    }

    #[test]
    fn settings_that_are_written_in_another_way_are_refused() {
        for (text, reason) in [
            ("postgres:///shop?host=one:5433", NotFound::PortInHost),
            ("host=one:5433 user=app", NotFound::PortInHost),
            ("host=db port=x", NotFound::BadPort),
            ("postgres://db/shop?port=70000", NotFound::BadPort),
            ("host=prod;port=5432;password=x", NotFound::Semicolons),
            ("Server=prod; Port=5432; Pwd=x;", NotFound::Semicolons),
            ("postgres://db/shop&password=x", NotFound::UnclearDatabase),
            (
                "jdbc:postgresql://db/shop;password=x",
                NotFound::UnclearDatabase,
            ),
        ] {
            assert_eq!(why_not(text), reason, "{text}");
        }
        let v6 = find_any("host=fe80::1 port=5433").expect("an IPv6 address");
        assert_eq!(shown(&v6), "-:-@fe80::1:5433/-");
        let password = find_any("host=db password=a;b=c user=app").expect("a password");
        assert_eq!(shown(&password), "app:a;b=c@db:-/-");
    }

    #[test]
    fn of_several_urls_none_is_taken() {
        for text in [
            "PROD=postgres://a:1@prod/x\nTEST=postgres://b:2@test/x",
            "postgres://${HOST}/x\npostgres://b:2@test/x",
            "postgres://a@prod/x postgres://b@test/x",
            "postgres://prod/x,postgres://test/x",
            "a:1@prod/x\nb:2@test/x",
        ] {
            assert_eq!(why_not(text), NotFound::SeveralUrls, "{text}");
        }
        // The same one twice, and one that is off.
        for text in [
            "A=postgres://a:1@prod/x\nB=postgres://a:1@prod/x",
            "# DATABASE_URL=postgres://b:2@test/x\nDATABASE_URL=postgres://a:1@prod/x",
        ] {
            let found = find_url(text).unwrap_or_else(|e| panic!("{text}: {e:?}"));
            assert_eq!(shown(&found), "a:1@prod:-/x");
        }
    }

    #[test]
    fn a_password_in_a_text_is_seen() {
        for text in [
            "app:x@db/shop",
            "my app:x@db",
            "https://me:x@example.com/shop",
            "mongodb://app:a b@db",
            "postgres://${HOST}/shop?password=x",
            "host=prod;port=5432;password=x",
            "Pwd = x",
            "DB_PASSWORD=x",
        ] {
            assert!(shows_password(text), "{text}");
        }
        for text in [
            "",
            "shop",
            "db.example.com:5432",
            "me@example.com",
            "git@github.com:me/shop.git",
            "https://example.com:80/shop",
            "mongodb://db",
            "a = 1",
        ] {
            assert!(!shows_password(text), "{text}");
        }
    }

    /// Numbers that look random, and are the same in every run.
    struct Dice(u64);

    impl Dice {
        fn below(&mut self, most: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 % most as u64) as usize
        }

        fn pick<'a>(&mut self, from: &[&'a str]) -> &'a str {
            from[self.below(from.len())]
        }

        fn text(&mut self, from: &[&str], most: usize) -> String {
            (0..=self.below(most)).map(|_| self.pick(from)).collect()
        }
    }

    const SIGNS: [&str; 16] = [
        "a", "Z", "7", "1", "é", "@", ":", "/", "?", "#", "=", "&", "%", ".", ",", "p",
    ];
    const HOSTS: [&str; 6] = [
        "db",
        "db.example.com",
        "10.0.0.1",
        "[::1]",
        "s-1",
        "localhost",
    ];
    /// What follows the port, also with an `@` that has nothing to do with it.
    const ENDS: [&str; 6] = [
        "",
        "?sslmode=require",
        "?application_name=me@other",
        "#me@other",
        " # postgres://b:3@other/y",
        "?application_name=me@other # b:3@other/y",
    ];

    #[test]
    fn a_random_url_with_encoded_signs_comes_back_as_it_was() {
        let encoded =
            |text: &str| -> String { text.bytes().map(|b| format!("%{b:02X}")).collect() };
        let mut dice = Dice(26);
        for _ in 0..5_000 {
            let [user, password, database] = [(); 3].map(|()| dice.text(&SIGNS, 8));
            let (host, port) = (dice.pick(&HOSTS), 1 + dice.below(65_535));
            let end = dice.pick(&ENDS);
            let [u, p, d] = [&user, &password, &database].map(|text| encoded(text));
            let url = format!("postgres://{u}:{p}@{host}:{port}/{d}{end}");
            let found = find_url(&url).unwrap_or_else(|e| panic!("{url}: {e:?}"));
            let host = host.trim_matches(['[', ']']);
            let expected = format!("{user}:{password}@{host}:{port}/{database}");
            assert_eq!(shown(&found), expected, "{url}");
        }
    }

    #[test]
    fn a_raw_password_never_gives_another_host_or_a_part_of_itself() {
        let mut dice = Dice(27);
        let mut found_all = 0;
        for _ in 0..15_000 {
            let password = dice.text(&SIGNS, 8);
            let (host, end) = (dice.pick(&HOSTS), dice.pick(&ENDS));
            let url = format!("postgres://app:{password}@{host}:5433/shop{end}");
            let Ok(found) = find_url(&url) else {
                continue;
            };
            found_all += 1;
            let host = host.trim_matches(['[', ']']);
            let expected = format!("app:{}@{host}:5433/shop", decoded(&password));
            assert_eq!(shown(&found), expected, "{url}");
        }
        assert!(found_all > 5_000, "{found_all}");
    }

    /// The host is what stands in the address part, or nothing is filled in.
    #[test]
    fn the_host_of_any_text_is_in_its_address_part() {
        let signs = [
            "a", "b", "7", ":", "/", "?", "#", "@", "@", "=", "&", " ", "x=", ".", "%40", "/s",
        ];
        let mut dice = Dice(28);
        let mut found_all = 0;
        for _ in 0..15_000 {
            let text = dice.text(&signs, 12);
            let Ok(found) = find_url(&format!("postgres://{text}")) else {
                continue;
            };
            found_all += 1;
            let url = text.split_whitespace().next().expect("a URL");
            let address = url.split(['/', '?', '#']).next().expect("an address");
            let server = address.rsplit('@').next().expect("a server");
            let host = server.split(':').next().expect("a host");
            let host = decoded(host);
            if found.host.as_deref() != Some(&host) {
                // Only for a password that makes the address part no server.
                let port = server.split_once(':').map_or("", |(_, port)| port);
                let odd =
                    !address.contains('@') && port.parse::<u16>().is_err() && !port.is_empty();
                assert!(odd, "{text:?}: {}", shown(&found));
                let shown = found.host.expect("a host");
                assert!(url.contains(&format!("@{shown}")), "{text:?}: {shown}");
            }
        }
        assert!(found_all > 500, "{found_all}");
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
        use Tls::{Checked, NotUnderstood, Off, On, Open};
        for (query, expected) in [
            ("", None),
            ("connect_timeout=10", None),
            ("sslmode=disable", Some(Off)),
            ("useSSL=false", Some(Off)),
            ("ssl=off", Some(Off)),
            ("encrypt=no", Some(Off)),
            ("sslmode=require", Some(On)),
            ("ssl-mode=REQUIRED", Some(On)),
            ("ssl=true", Some(On)),
            ("ssl=on", Some(On)),
            ("ssl=yes", Some(On)),
            ("ssl", Some(On)),
            ("requireSSL=true", Some(On)),
            ("encrypt=true", Some(On)),
            ("tls=skip-verify", Some(On)),
            ("ssl={\"rejectUnauthorized\":false}", Some(On)),
            ("ssl={}", Some(On)),
            ("sslaccept=accept_invalid_certs", Some(On)),
            ("sslmode=verify-ca", Some(Checked)),
            ("sslmode=verify-full", Some(Checked)),
            ("sslMode=VERIFY_IDENTITY", Some(Checked)),
            ("ssl={\"rejectUnauthorized\":true}", Some(Checked)),
            ("ssl=%7B%22rejectUnauthorized%22%3Atrue%7D", Some(Checked)),
            ("sslaccept=strict", Some(Checked)),
            ("sslrootcert=/ca.pem", Some(Checked)),
            ("ssl-ca=/ca.pem", Some(Checked)),
            ("useSSL=true&verifyServerCertificate=true", Some(Checked)),
            ("useSSL=true&trustServerCertificate=true", Some(On)),
            ("sslmode=prefer", Some(Open)),
            ("sslmode=allow", Some(Open)),
            ("ssl-mode=PREFERRED", Some(Open)),
            ("requireSSL=false", Some(Open)),
            ("tls=custom", Some(NotUnderstood)),
            ("sslmode=verify", Some(NotUnderstood)),
            ("sslmode=", Some(NotUnderstood)),
            ("sslcert=/me.pem", Some(NotUnderstood)),
            ("enableTLS=true", Some(NotUnderstood)),
            ("secure=true", Some(NotUnderstood)),
            ("channel_binding=require", Some(NotUnderstood)),
            ("sslmode=require&channel_binding=require", Some(On)),
            ("sslmode=disable&secure=true", Some(Off)),
            // Names can be encoded too.
            ("%73slmode=verify-full", Some(Checked)),
            ("%73sl", Some(On)),
            ("ssl%72ootcert=/ca.pem", Some(Checked)),
            // The safe one of two, but what is off stays off.
            ("useSSL=false&sslMode=REQUIRED", Some(On)),
            ("sslMode=REQUIRED&useSSL=false", Some(On)),
            ("sslmode=require&sslrootcert=/ca.pem", Some(Checked)),
            ("sslrootcert=/ca.pem&sslmode=disable", Some(Off)),
            ("sslmode=disable&sslsni=1", Some(Off)),
            ("sslmode=prefer&sslsni=1", Some(NotUnderstood)),
            ("connect_timeout=10&sslmode=require#main", Some(On)),
        ] {
            let found = find_url(&format!("mysql://db/shop?{query}")).unwrap();
            assert_eq!(found.tls, expected, "{query}");
        }
        let found = find_any("host=db sslmode=verify-full").unwrap();
        assert_eq!(found.tls, Some(Checked));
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
