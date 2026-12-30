//! The words a server does not take as a name without quotes. The integration
//! tests of the adapters check these lists against real servers.

use std::sync::LazyLock;

use super::Dialect;

/// MySQL 8.4 and MariaDB 11 together.
const MYSQL: &str = "ACCESSIBLE ADD ALL ALTER ANALYZE AND AS ASC ASENSITIVE BEFORE BETWEEN BIGINT BINARY BLOB BOTH \
BY CALL CASCADE CASE CHANGE CHAR CHARACTER CHECK COLLATE COLUMN CONDITION CONSTRAINT CONTINUE \
CONVERT CREATE CROSS CUBE CUME_DIST CURRENT_DATE CURRENT_ROLE CURRENT_TIME CURRENT_TIMESTAMP \
CURRENT_USER CURSOR DATABASE DATABASES DAY_HOUR DAY_MICROSECOND DAY_MINUTE DAY_SECOND DEC \
DECIMAL DECLARE DEFAULT DELAYED DELETE DELETE_DOMAIN_ID DENSE_RANK DESC DESCRIBE DETERMINISTIC \
DISTINCT DISTINCTROW DIV DOUBLE DO_DOMAIN_IDS DROP DUAL EACH ELSE ELSEIF EMPTY ENCLOSED \
ESCAPED EXCEPT EXISTS EXIT EXPLAIN FALSE FETCH FIRST_VALUE FLOAT FLOAT4 FLOAT8 FOR FORCE \
FOREIGN FROM FULLTEXT FUNCTION GENERATED GET GRANT GROUP GROUPING GROUPS HAVING HIGH_PRIORITY \
HOUR_MICROSECOND HOUR_MINUTE HOUR_SECOND IF IGNORE IGNORE_DOMAIN_IDS IN INDEX INFILE INNER \
INOUT INSENSITIVE INSERT INT INT1 INT2 INT3 INT4 INT8 INTEGER INTERSECT INTERVAL INTO \
IO_AFTER_GTIDS IO_BEFORE_GTIDS IS ITERATE JOIN JSON_TABLE KEY KEYS KILL LAG LAST_VALUE LATERAL \
LEAD LEADING LEAVE LEFT LIKE LIMIT LINEAR LINES LOAD LOCALTIME LOCALTIMESTAMP LOCK LONG \
LONGBLOB LONGTEXT LOOP LOW_PRIORITY MANUAL MASTER_BIND MASTER_DEMOTE_TO_REPLICA \
MASTER_DEMOTE_TO_SLAVE MASTER_SSL_VERIFY_SERVER_CERT MATCH MAXVALUE MEDIUMBLOB MEDIUMINT \
MEDIUMTEXT MIDDLEINT MINUTE_MICROSECOND MINUTE_SECOND MOD MODIFIES NATURAL NOT \
NO_WRITE_TO_BINLOG NTH_VALUE NTILE NULL NUMERIC OF OFFSET ON OPTIMIZE OPTIMIZER_COSTS OPTION \
OPTIONALLY OR ORDER OUT OUTER OUTFILE OVER PAGE_CHECKSUM PARALLEL PARSE_VCOL_EXPR PARTITION \
PERCENT_RANK PORTION PRECISION PRIMARY PROCEDURE PURGE QUALIFY RANGE RANK READ READS \
READ_WRITE REAL RECURSIVE REFERENCES REF_SYSTEM_ID REGEXP RELEASE RENAME REPEAT REPLACE \
REQUIRE RESIGNAL RESTRICT RETURN RETURNING REVOKE RIGHT RLIKE ROW ROWNUM ROWS ROW_NUMBER \
SCHEMA SCHEMAS SECOND_MICROSECOND SELECT SENSITIVE SEPARATOR SET SHOW SIGNAL SMALLINT SPATIAL \
SPECIFIC SQL SQLEXCEPTION SQLSTATE SQLWARNING SQL_AFTER_GTIDS SQL_BEFORE_GTIDS SQL_BIG_RESULT \
SQL_BUFFER_RESULT SQL_CACHE SQL_CALC_FOUND_ROWS SQL_NO_CACHE SQL_SMALL_RESULT SSL STARTING \
STATS_AUTO_RECALC STATS_PERSISTENT STATS_SAMPLE_PAGES STORED STRAIGHT_JOIN SYSTEM TABLE \
TABLESAMPLE TERMINATED THEN TINYBLOB TINYINT TINYTEXT TO TRAILING TRIGGER TRUE UNDO UNION \
UNIQUE UNLOCK UNSIGNED UPDATE USAGE USE USING UTC_DATE UTC_TIME UTC_TIMESTAMP VALUES VARBINARY \
VARCHAR VARCHARACTER VARYING VECTOR VIRTUAL WHEN WHERE WHILE WINDOW WITH WRITE XOR YEAR_MONTH \
ZEROFILL";

/// PostgreSQL 17, with the words that can only name a function or type.
const POSTGRES: &str = "ALL ANALYSE ANALYZE AND ANY ARRAY AS ASC ASYMMETRIC AUTHORIZATION BINARY \
BOTH CASE CAST CHECK COLLATE COLLATION COLUMN CONCURRENTLY CONSTRAINT CREATE CROSS CURRENT_CATALOG \
CURRENT_DATE CURRENT_ROLE CURRENT_SCHEMA CURRENT_TIME CURRENT_TIMESTAMP CURRENT_USER DEFAULT \
DEFERRABLE DESC DISTINCT DO ELSE END EXCEPT FALSE FETCH FOR FOREIGN FREEZE FROM FULL GRANT GROUP \
HAVING ILIKE IN INITIALLY INNER INTERSECT INTO IS ISNULL JOIN LATERAL LEADING LEFT LIKE LIMIT \
LOCALTIME LOCALTIMESTAMP NATURAL NOT NOTNULL NULL OFFSET ON ONLY OR ORDER OUTER OVERLAPS PLACING \
PRIMARY REFERENCES RETURNING RIGHT SELECT SESSION_USER SIMILAR SOME SYMMETRIC SYSTEM_USER TABLE \
TABLESAMPLE THEN TO TRAILING TRUE UNION UNIQUE USER USING VARIADIC VERBOSE WHEN WHERE WINDOW WITH";

/// The words of a list by [`slot`]. The suggestions look up every word before the
/// caret until one is reserved, on every key.
type Slots = Vec<Vec<&'static str>>;

/// Few words have the same length and first letter. `None` for what is in no list.
fn slot(word: &str) -> Option<usize> {
    let first = word.bytes().next().filter(u8::is_ascii_alphabetic)?;
    Some(word.len() * 32 + usize::from(first & 31))
}

fn slots(list: &'static str) -> Slots {
    let mut slots = Slots::new();
    for word in list.split(' ') {
        let slot = slot(word).expect("starts with a letter");
        if slots.len() <= slot {
            slots.resize(slot + 1, Vec::new());
        }
        slots[slot].push(word);
    }
    slots
}

impl Dialect {
    /// Whether a name like this needs quotes, in any case.
    pub fn is_reserved(self, word: &str) -> bool {
        static MYSQL_SLOTS: LazyLock<Slots> = LazyLock::new(|| slots(MYSQL));
        static POSTGRES_SLOTS: LazyLock<Slots> = LazyLock::new(|| slots(POSTGRES));
        let slots = match self {
            Dialect::MySql => &MYSQL_SLOTS,
            Dialect::Postgres => &POSTGRES_SLOTS,
        };
        slot(word)
            .and_then(|slot| slots.get(slot))
            .is_some_and(|words| words.iter().any(|w| w.eq_ignore_ascii_case(word)))
    }

    /// An identifier as a person would write it: in quotes only when it has to
    /// be.
    pub fn ident(self, name: &str) -> String {
        let fits = |c: char| match self {
            Dialect::MySql => c.is_ascii_alphanumeric() || c == '_' || c == '$' || !c.is_ascii(),
            // Without quotes the server reads capitals as small letters.
            Dialect::Postgres => c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_',
        };
        let starts = |c: char| !c.is_ascii_digit() && c != '$';
        let bare = name.starts_with(starts) && name.chars().all(fits) && !self.is_reserved(name);
        if bare {
            name.to_string()
        } else {
            self.quote_ident(name)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_words_of_the_list_are_reserved_and_no_others() {
        for (dialect, list) in [(Dialect::MySql, MYSQL), (Dialect::Postgres, POSTGRES)] {
            let in_list = |word: &str| list.split(' ').any(|w| w.eq_ignore_ascii_case(word));
            for word in format!("{MYSQL} {POSTGRES}").split(' ') {
                assert_eq!(dialect.is_reserved(word), in_list(word), "{word}");
                assert_eq!(dialect.is_reserved(&word.to_lowercase()), in_list(word));
                let longer = format!("{word}S");
                for other in [&word[1..], &word[..word.len() - 1], &longer] {
                    assert_eq!(dialect.is_reserved(other), in_list(other), "{other}");
                }
            }
            for word in ["", "é", "sélect", "_", "1", "@from", "FROM WHERE", "from "] {
                assert!(!dialect.is_reserved(word), "{word}");
            }
        }
    }

    #[test]
    fn a_name_gets_quotes_only_when_it_has_to() {
        let my = |name| Dialect::MySql.ident(name);
        assert_eq!(my("customer_id"), "customer_id");
        assert_eq!(my("Customer"), "Customer");
        assert_eq!(my("order"), "`order`");
        assert_eq!(my("first name"), "`first name`");
        assert_eq!(my("2fa"), "`2fa`");
        let pg = |name| Dialect::Postgres.ident(name);
        assert_eq!(pg("customer_id"), "customer_id");
        assert_eq!(pg("Customer"), "\"Customer\"");
        assert_eq!(pg("user"), "\"user\"");
        assert_eq!(pg("naïve"), "\"naïve\"");
        assert_eq!(my(""), "``");
    }
}
