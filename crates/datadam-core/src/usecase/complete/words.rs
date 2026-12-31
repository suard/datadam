//! The SQL that can be suggested itself: words and functions.

use super::scope::Clause;
use crate::domain::Dialect;

type Words = &'static [&'static str];

pub(super) fn statements(dialect: Dialect) -> Vec<&'static str> {
    let own: Words = match dialect {
        Dialect::MySql => &["REPLACE INTO", "DESCRIBE", "USE", "START TRANSACTION"],
        Dialect::Postgres => &["VACUUM", "REFRESH MATERIALIZED VIEW", "BEGIN", "TABLE"],
    };
    let shared: Words = &[
        "SELECT",
        "INSERT INTO",
        "UPDATE",
        "DELETE FROM",
        "WITH",
        "EXPLAIN",
        "SHOW",
        "CREATE",
        "ALTER TABLE",
        "DROP",
        "TRUNCATE TABLE",
        "ANALYZE",
        "COMMIT",
        "ROLLBACK",
        "SET",
        "CALL",
        "GRANT",
        "REVOKE",
    ];
    [shared, own].concat()
}

/// What always follows this word. `None` when that depends on more.
pub(super) fn after(dialect: Dialect, word: &str) -> Option<Words> {
    let my = dialect == Dialect::MySql;
    Some(match word {
        "GROUP" | "ORDER" | "PARTITION" => &["BY"],
        "LEFT" | "RIGHT" | "FULL" => &["JOIN", "OUTER JOIN"],
        "NATURAL" => &["JOIN", "LEFT JOIN", "RIGHT JOIN"],
        "INNER" | "CROSS" | "OUTER" => &["JOIN"],
        "INSERT" if my => &["INTO", "IGNORE INTO"],
        "INSERT" => &["INTO"],
        "NULLS" => &["FIRST", "LAST"],
        "DUPLICATE" => &["KEY UPDATE"],
        "DO" => &["UPDATE SET", "NOTHING"],
        "FOR" if my => &["UPDATE", "SHARE"],
        "FOR" => &["UPDATE", "SHARE", "NO KEY UPDATE", "KEY SHARE"],
        "CREATE" if my => &[
            "TABLE",
            "VIEW",
            "INDEX",
            "UNIQUE INDEX",
            "TEMPORARY TABLE",
            "OR REPLACE VIEW",
            "DATABASE",
            "TRIGGER",
            "FUNCTION",
            "PROCEDURE",
            "USER",
        ],
        "CREATE" => &[
            "TABLE",
            "VIEW",
            "INDEX",
            "UNIQUE INDEX",
            "MATERIALIZED VIEW",
            "TEMPORARY TABLE",
            "OR REPLACE VIEW",
            "SCHEMA",
            "DATABASE",
            "TYPE",
            "SEQUENCE",
            "EXTENSION",
            "TRIGGER",
            "FUNCTION",
            "ROLE",
        ],
        "SHOW" if my => &[
            "TABLES",
            "DATABASES",
            "CREATE TABLE",
            "COLUMNS FROM",
            "INDEX FROM",
            "PROCESSLIST",
            "VARIABLES LIKE",
            "STATUS LIKE",
            "WARNINGS",
            "GRANTS",
            "FULL PROCESSLIST",
            "TABLE STATUS",
        ],
        "SHOW" => &["ALL", "search_path", "server_version", "TimeZone"],
        _ => return None,
    })
}

pub(super) fn after_drop(dialect: Dialect) -> Words {
    match dialect {
        Dialect::MySql => &[
            "TABLE", "VIEW", "INDEX", "DATABASE", "TRIGGER", "FUNCTION", "USER",
        ],
        Dialect::Postgres => &[
            "TABLE",
            "VIEW",
            "INDEX",
            "MATERIALIZED VIEW",
            "SCHEMA",
            "DATABASE",
            "TYPE",
            "SEQUENCE",
            "EXTENSION",
            "FUNCTION",
            "ROLE",
        ],
    }
}

/// After a table with its alias.
pub(super) fn after_table(dialect: Dialect, verb: &str) -> Vec<&'static str> {
    let mut out: Vec<&str> = Vec::new();
    match verb {
        "UPDATE" => out.push("SET"),
        "DELETE" => out.push("WHERE"),
        _ => {}
    }
    out.extend([
        "JOIN",
        "LEFT JOIN",
        "INNER JOIN",
        "RIGHT JOIN",
        "CROSS JOIN",
        "WHERE",
        "GROUP BY",
        "ORDER BY",
        "HAVING",
        "LIMIT",
        "OFFSET",
        "UNION",
        "UNION ALL",
        "ON",
        "USING",
        "AS",
        "EXCEPT",
        "INTERSECT",
        "FOR UPDATE",
    ]);
    match dialect {
        Dialect::MySql => out.extend(["FORCE INDEX", "USE INDEX", "IGNORE INDEX"]),
        Dialect::Postgres => out.extend(["FULL JOIN", "RETURNING", "TABLESAMPLE"]),
    }
    out
}

/// Those of [`operators`] that end the clause they come after.
pub(super) const OTHER_CLAUSES: Words = &[
    "GROUP BY",
    "HAVING",
    "ORDER BY",
    "LIMIT",
    "OFFSET",
    "UNION",
    "UNION ALL",
    "EXCEPT",
    "INTERSECT",
    "FOR UPDATE",
    "RETURNING",
    "RIGHT JOIN",
    "CROSS JOIN",
];

/// After a finished value or column.
pub(super) fn operators(dialect: Dialect, clause: Clause, inside: bool) -> Vec<&'static str> {
    let mut out: Vec<&str> = Vec::new();
    if !inside {
        out.extend::<Words>(match clause {
            Clause::Select => &["FROM", "AS"],
            Clause::On => &["AND", "OR", "WHERE", "JOIN", "LEFT JOIN", "INNER JOIN"],
            Clause::GroupBy => &["HAVING", "ORDER BY", "LIMIT"],
            Clause::OrderBy => &["DESC", "ASC", "LIMIT"],
            Clause::Limit => &["OFFSET"],
            Clause::Set => &["WHERE"],
            _ => &["AND", "OR"],
        });
    }
    out.extend([
        "AND",
        "OR",
        "IS NULL",
        "IS NOT NULL",
        "IN",
        "NOT IN",
        "LIKE",
        "NOT LIKE",
        "BETWEEN",
        "NOT BETWEEN",
        "IS",
        "NOT",
        "THEN",
        "ELSE",
        "WHEN",
        "END",
        "COLLATE",
    ]);
    match dialect {
        Dialect::MySql => out.extend(["REGEXP", "DIV", "XOR"]),
        Dialect::Postgres => out.extend([
            "ILIKE",
            "NOT ILIKE",
            "SIMILAR TO",
            "IS DISTINCT FROM",
            "IS NOT DISTINCT FROM",
            "AT TIME ZONE",
            "FILTER",
        ]),
    }
    out.push("OVER");
    if inside {
        out.extend([
            "AS",
            "ORDER BY",
            "DESC",
            "ASC",
            "PARTITION BY",
            "ROWS BETWEEN",
            "FROM",
        ]);
        if dialect == Dialect::MySql {
            out.push("SEPARATOR");
        }
        return out;
    }
    out.extend::<Words>(match clause {
        Clause::Select => &["INTO", "WHERE", "UNION", "UNION ALL", "LIMIT", "ORDER BY"],
        Clause::GroupBy if dialect == Dialect::MySql => &["WITH ROLLUP", "UNION", "UNION ALL"],
        Clause::OrderBy => &["OFFSET", "FOR UPDATE"],
        Clause::Limit => &["FOR UPDATE", "UNION", "UNION ALL"],
        _ => &[
            "GROUP BY",
            "ORDER BY",
            "HAVING",
            "LIMIT",
            "UNION",
            "UNION ALL",
            "FOR UPDATE",
            "EXCEPT",
            "INTERSECT",
            "RIGHT JOIN",
            "CROSS JOIN",
        ],
    });
    if dialect == Dialect::Postgres {
        out.push("RETURNING");
        if clause == Clause::OrderBy {
            out.extend(["NULLS LAST", "NULLS FIRST"]);
        }
    }
    let mut seen = std::collections::HashSet::new();
    out.retain(|w| seen.insert(*w));
    out
}

/// Where a value can start.
pub(super) fn operands(dialect: Dialect) -> Words {
    match dialect {
        Dialect::MySql => &[
            "CASE",
            "WHEN",
            "NULL",
            "NOT",
            "EXISTS",
            "TRUE",
            "FALSE",
            "INTERVAL",
            "BINARY",
            "CURRENT_TIMESTAMP",
            "CURRENT_DATE",
            "DEFAULT",
        ],
        Dialect::Postgres => &[
            "CASE",
            "WHEN",
            "NULL",
            "NOT",
            "EXISTS",
            "TRUE",
            "FALSE",
            "INTERVAL",
            "ARRAY",
            "ANY",
            "CURRENT_TIMESTAMP",
            "CURRENT_DATE",
            "DEFAULT",
            "LATERAL",
        ],
    }
}

pub(super) fn alter(dialect: Dialect) -> Words {
    match dialect {
        Dialect::MySql => &[
            "ADD COLUMN",
            "DROP COLUMN",
            "MODIFY COLUMN",
            "CHANGE COLUMN",
            "RENAME COLUMN",
            "RENAME TO",
            "ADD INDEX",
            "ADD UNIQUE INDEX",
            "ADD PRIMARY KEY",
            "ADD CONSTRAINT",
            "ADD FOREIGN KEY",
            "DROP INDEX",
            "DROP FOREIGN KEY",
            "DROP PRIMARY KEY",
            "AFTER",
            "FIRST",
            "NOT NULL",
            "DEFAULT",
            "AUTO_INCREMENT",
            "COMMENT",
            "ENGINE",
            "REFERENCES",
        ],
        Dialect::Postgres => &[
            "ADD COLUMN",
            "DROP COLUMN",
            "ALTER COLUMN",
            "RENAME COLUMN",
            "RENAME TO",
            "ADD CONSTRAINT",
            "ADD PRIMARY KEY",
            "ADD FOREIGN KEY",
            "DROP CONSTRAINT",
            "SET NOT NULL",
            "DROP NOT NULL",
            "SET DEFAULT",
            "DROP DEFAULT",
            "NOT NULL",
            "DEFAULT",
            "OWNER TO",
            "SET SCHEMA",
            "REFERENCES",
            "USING",
        ],
    }
}

/// In `CREATE` and everything else we do not follow closely.
pub(super) fn other(dialect: Dialect) -> Vec<&'static str> {
    let shared: Words = &[
        "PRIMARY KEY",
        "NOT NULL",
        "NULL",
        "DEFAULT",
        "UNIQUE",
        "REFERENCES",
        "FOREIGN KEY",
        "CONSTRAINT",
        "CHECK",
        "IF NOT EXISTS",
        "IF EXISTS",
        "ON",
        "ON DELETE CASCADE",
        "ON UPDATE CASCADE",
        "AS",
        "CASCADE",
        "CURRENT_TIMESTAMP",
        "TO",
        "BEGIN",
        "END",
        "LIKE",
        "SELECT",
    ];
    let own: Words = match dialect {
        Dialect::MySql => &[
            "AUTO_INCREMENT",
            "COMMENT",
            "KEY",
            "ENGINE",
            "CHARSET",
            "UNSIGNED",
        ],
        Dialect::Postgres => &["GENERATED ALWAYS AS IDENTITY", "USING", "CONCURRENTLY"],
    };
    [shared, own, types(dialect)].concat()
}

pub(super) fn types(dialect: Dialect) -> Words {
    match dialect {
        Dialect::MySql => &[
            "INT",
            "BIGINT",
            "SMALLINT",
            "TINYINT",
            "DECIMAL",
            "FLOAT",
            "DOUBLE",
            "CHAR",
            "VARCHAR",
            "TEXT",
            "LONGTEXT",
            "DATE",
            "DATETIME",
            "TIMESTAMP",
            "TIME",
            "JSON",
            "BLOB",
            "BOOLEAN",
            "ENUM",
            "SIGNED",
            "UNSIGNED",
        ],
        Dialect::Postgres => &[
            "integer",
            "bigint",
            "smallint",
            "numeric",
            "real",
            "double precision",
            "text",
            "varchar",
            "boolean",
            "date",
            "timestamp",
            "timestamptz",
            "time",
            "interval",
            "uuid",
            "json",
            "jsonb",
            "bytea",
            "serial",
            "bigserial",
        ],
    }
}

/// Name, arguments and what it gives.
pub(super) type Function = (&'static str, &'static str, &'static str);

const SHARED: &[Function] = &[
    ("COUNT", "expr", "How many rows, or how many are not NULL"),
    ("SUM", "expr", "All values together"),
    ("AVG", "expr", "The average"),
    ("MIN", "expr", "The smallest value"),
    ("MAX", "expr", "The largest value"),
    ("COALESCE", "a, b, …", "The first that is not NULL"),
    (
        "NULLIF",
        "a, b",
        "NULL when both are the same, else the first",
    ),
    ("CONCAT", "a, b, …", "Texts after each other"),
    (
        "CONCAT_WS",
        "separator, a, b, …",
        "Texts with a separator between them",
    ),
    ("LOWER", "text", "In small letters"),
    ("UPPER", "text", "In capitals"),
    ("LENGTH", "text", "How long a text is"),
    ("CHAR_LENGTH", "text", "How many characters a text has"),
    ("TRIM", "text", "Without spaces around it"),
    (
        "SUBSTRING",
        "text, start, length",
        "A part of a text; the first letter is 1",
    ),
    ("REPLACE", "text, from, to", "With every `from` replaced"),
    ("LEFT", "text, n", "The first n characters"),
    ("RIGHT", "text, n", "The last n characters"),
    ("LPAD", "text, length, fill", "Filled up on the left"),
    ("REVERSE", "text", "Back to front"),
    ("ROUND", "number, decimals", "Rounded"),
    ("FLOOR", "number", "Rounded down"),
    ("CEIL", "number", "Rounded up"),
    ("ABS", "number", "Without its sign"),
    ("MOD", "a, b", "What is left after dividing"),
    ("GREATEST", "a, b, …", "The largest of these"),
    ("LEAST", "a, b, …", "The smallest of these"),
    ("NOW", "", "Date and time of now"),
    ("CAST", "expr AS type", "As another type"),
    ("EXTRACT", "unit FROM date", "A part of a date"),
    ("ROW_NUMBER", "", "The number of the row in its window"),
    ("RANK", "", "The rank in its window, with gaps"),
    ("DENSE_RANK", "", "The rank in its window, without gaps"),
    ("LAG", "expr, n", "The value n rows before, in its window"),
    ("LEAD", "expr, n", "The value n rows on, in its window"),
    ("FIRST_VALUE", "expr", "The first value in its window"),
    ("LAST_VALUE", "expr", "The last value in its window"),
];

const MYSQL: &[Function] = &[
    ("IF", "condition, then, else", "One of two values"),
    ("IFNULL", "a, b", "The second when the first is NULL"),
    ("GROUP_CONCAT", "expr", "The values of a group in one text"),
    (
        "DATE_FORMAT",
        "date, format",
        "A date as text, such as '%Y-%m-%d'",
    ),
    ("STR_TO_DATE", "text, format", "A text as date"),
    ("DATE_ADD", "date, INTERVAL n unit", "Later"),
    ("DATE_SUB", "date, INTERVAL n unit", "Earlier"),
    ("DATEDIFF", "a, b", "Days from b to a"),
    (
        "TIMESTAMPDIFF",
        "unit, from, to",
        "Whole units between two times",
    ),
    ("DATE", "expr", "Only the date"),
    ("YEAR", "date", "The year"),
    ("MONTH", "date", "The month, from 1"),
    ("DAY", "date", "The day of the month"),
    ("HOUR", "time", "The hour"),
    ("WEEK", "date", "The number of the week"),
    ("LAST_DAY", "date", "The last day of the month"),
    ("CURDATE", "", "The date of today"),
    ("UNIX_TIMESTAMP", "date", "Seconds since 1970"),
    ("FROM_UNIXTIME", "seconds", "A date from seconds since 1970"),
    ("CONVERT", "expr, type", "As another type"),
    (
        "LOCATE",
        "part, text",
        "Where a part is; 0 when it is not there",
    ),
    (
        "SUBSTRING_INDEX",
        "text, separator, n",
        "Up to the nth separator",
    ),
    (
        "FIND_IN_SET",
        "text, list",
        "Where it is in a list with commas",
    ),
    (
        "FIELD",
        "value, a, b, …",
        "Where it is in these; 0 when it is not there",
    ),
    (
        "REGEXP_REPLACE",
        "text, pattern, to",
        "With every match replaced",
    ),
    ("JSON_EXTRACT", "json, path", "A part of a document"),
    ("JSON_UNQUOTE", "json", "A JSON text without its quotes"),
    ("JSON_OBJECT", "key, value, …", "A document of these"),
    (
        "JSON_ARRAYAGG",
        "expr",
        "The values of a group as a JSON list",
    ),
    (
        "JSON_CONTAINS",
        "json, value",
        "Whether the value is in there",
    ),
    (
        "LAST_INSERT_ID",
        "",
        "The last AUTO_INCREMENT value of this session",
    ),
    ("UUID", "", "A new UUID"),
    ("RAND", "", "A random number from 0 to 1"),
    ("DATABASE", "", "The current database"),
    ("VERSION", "", "The version of the server"),
    ("ANY_VALUE", "expr", "One of the values of a group"),
    ("HEX", "expr", "In hexadecimal digits"),
    ("MD5", "text", "The MD5 hash"),
    (
        "VALUES",
        "column",
        "The value that would have been inserted",
    ),
];

const POSTGRES: &[Function] = &[
    (
        "STRING_AGG",
        "expr, separator",
        "The values of a group in one text",
    ),
    ("ARRAY_AGG", "expr", "The values of a group as an array"),
    ("JSON_AGG", "expr", "The values of a group as a JSON list"),
    ("JSONB_AGG", "expr", "The values of a group as a JSONB list"),
    ("JSONB_BUILD_OBJECT", "key, value, …", "A document of these"),
    ("JSONB_ARRAY_ELEMENTS", "jsonb", "A row for each element"),
    ("JSONB_SET", "jsonb, path, value", "With a part replaced"),
    ("TO_JSONB", "expr", "Any value as JSONB"),
    ("BOOL_AND", "expr", "Whether it is true for all rows"),
    ("BOOL_OR", "expr", "Whether it is true for one row or more"),
    (
        "DATE_TRUNC",
        "unit, date",
        "Rounded down, such as to 'month'",
    ),
    ("DATE_PART", "unit, date", "A part of a date, as a number"),
    (
        "AGE",
        "a, b",
        "The time between them in years, months and days",
    ),
    ("TO_CHAR", "value, format", "As text, such as 'YYYY-MM-DD'"),
    ("TO_DATE", "text, format", "A text as date"),
    ("TO_TIMESTAMP", "seconds", "A time from seconds since 1970"),
    ("TO_NUMBER", "text, format", "A text as number"),
    ("MAKE_DATE", "year, month, day", "A date"),
    ("GENERATE_SERIES", "from, to, step", "A row for each value"),
    ("UNNEST", "array", "A row for each element"),
    ("ARRAY_LENGTH", "array, dimension", "How many elements"),
    (
        "ARRAY_TO_STRING",
        "array, separator",
        "The elements in one text",
    ),
    ("STRING_TO_ARRAY", "text, separator", "The parts of a text"),
    ("SPLIT_PART", "text, separator, n", "The nth part of a text"),
    (
        "POSITION",
        "part IN text",
        "Where a part is; 0 when it is not there",
    ),
    (
        "REGEXP_REPLACE",
        "text, pattern, to, flags",
        "With a match replaced; 'g' for all",
    ),
    (
        "REGEXP_MATCHES",
        "text, pattern, flags",
        "The matching parts",
    ),
    ("INITCAP", "text", "Every word with a capital"),
    ("FORMAT", "format, a, …", "Filled in, such as '%s'"),
    ("RANDOM", "", "A random number from 0 to 1"),
    ("GEN_RANDOM_UUID", "", "A new UUID"),
    ("MD5", "text", "The MD5 hash"),
    ("CURRENT_DATABASE", "", "The current database"),
    ("CURRENT_SETTING", "name", "The value of a setting"),
    ("VERSION", "", "The version of the server"),
    ("NEXTVAL", "sequence", "The next number of a sequence"),
    ("PG_SIZE_PRETTY", "bytes", "A size that is easy to read"),
    (
        "PG_TOTAL_RELATION_SIZE",
        "table",
        "Bytes on disk, with the indexes",
    ),
];

pub(super) fn functions(dialect: Dialect) -> impl Iterator<Item = &'static Function> {
    SHARED.iter().chain(match dialect {
        Dialect::MySql => MYSQL,
        Dialect::Postgres => POSTGRES,
    })
}
