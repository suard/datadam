//! Which functions a query calls, and whether all of them are built in the
//! server and change nothing. Only then can the server stop halfway, or the
//! query run again, without anyone noticing.
//!
//! What a name in the text does not say stays unseen here: a view, an operator
//! or a cast can call a function too.

use super::DriverKind;
use super::sql::{Token, TokenKind, tokenize};

/// Whether every function that `statement` calls is a known one. A name in
/// quotes or with a schema can be anybody's, so that is not one. Neither does
/// a statement pass that sets a variable or takes a number from a sequence.
pub fn calls_only_known(server: DriverKind, statement: &str) -> bool {
    let words = Words::of(server, statement);
    (0..words.len()).all(|i| !words.takes_a_number(i) && (!words.is_call(i) || words.is_known(i)))
}

/// The functions that count as known, in lower case.
pub fn known_functions(server: DriverKind) -> impl Iterator<Item = &'static str> {
    lists(server).iter().flat_map(|list| list.iter().copied())
}

fn lists(server: DriverKind) -> &'static [&'static [&'static str]] {
    match server {
        DriverKind::MySql => &[BOTH, ONLY_MYSQL],
        DriverKind::MariaDb => &[BOTH, ONLY_MARIADB],
        DriverKind::Postgres => &[POSTGRES],
    }
}

/// A statement without its spaces and comments.
struct Words<'a> {
    server: DriverKind,
    statement: &'a str,
    tokens: Vec<Token>,
}

impl<'a> Words<'a> {
    fn of(server: DriverKind, statement: &'a str) -> Self {
        let tokens = tokenize(server.dialect(), statement)
            .into_iter()
            .filter(|t| !matches!(t.kind, TokenKind::Whitespace | TokenKind::Comment))
            .collect();
        Self {
            server,
            statement,
            tokens,
        }
    }

    fn len(&self) -> usize {
        self.tokens.len()
    }

    fn text(&self, i: usize) -> &'a str {
        let token = self.tokens.get(i);
        token.map_or("", |t| &self.statement[t.range.clone()])
    }

    /// Whether this is the word or punctuation `word`, and not a name in quotes
    /// or a string.
    fn is(&self, i: usize, word: &str) -> bool {
        let quoted = |t: &Token| matches!(t.kind, TokenKind::QuotedIdent | TokenKind::String);
        self.text(i).eq_ignore_ascii_case(word) && !self.tokens.get(i).is_some_and(quoted)
    }

    fn is_any(&self, i: usize, words: &[&str]) -> bool {
        words.iter().any(|word| self.is(i, word))
    }

    /// Whether nothing is between this and what comes before it.
    fn touches_previous(&self, i: usize) -> bool {
        i > 0 && self.tokens[i - 1].range.end == self.tokens[i].range.start
    }

    /// `@a := 1`, `NEXT VALUE FOR s`, and Oracle's `s.NEXTVAL` in MariaDB.
    fn takes_a_number(&self, i: usize) -> bool {
        self.server != DriverKind::Postgres
            && (self.is(i, ":") && self.is(i + 1, "=")
                || self.is(i, "NEXT") && self.is(i + 1, "VALUE") && self.is(i + 2, "FOR")
                || i > 0
                    && self.is(i - 1, ".")
                    && self
                        .text(i)
                        .trim_matches('`')
                        .eq_ignore_ascii_case("NEXTVAL"))
    }

    /// Whether this is a name with its arguments behind it.
    fn is_call(&self, i: usize) -> bool {
        let is_name = match self.tokens[i].kind {
            TokenKind::Keyword | TokenKind::Word | TokenKind::QuotedIdent => true,
            // `1st(…)` and, with ANSI_QUOTES, `"f"(…)`.
            TokenKind::Number | TokenKind::String => self.server != DriverKind::Postgres,
            _ => false,
        };
        is_name
            && self.is(i + 1, "(")
            && !self.is_syntax(i)
            && !self.is_type_or_alias(i)
            && !self.is_cte(i)
    }

    /// Words of the language itself. Those that can also be the name of a
    /// function only count in their own place.
    fn is_syntax(&self, i: usize) -> bool {
        if i > 0 && self.is(i - 1, ".") {
            return false;
        }
        let postgres = self.server == DriverKind::Postgres;
        let before = |words: &[&str]| i > 0 && self.is_any(i - 1, words);
        self.is_any(i, RESERVED)
            || self.is_any(
                i,
                if postgres {
                    POSTGRES_RESERVED
                } else {
                    MYSQL_RESERVED
                },
            )
            || self.is(i, "BY") && before(&["ORDER", "GROUP", "PARTITION"])
            || self.is_any(i, &["ANY", "SOME"]) && self.is_any(i + 2, QUERY)
            || self.is_any(i, &["ROLLUP", "CUBE"]) && before(&["BY"])
            || self.is(i, "SETS") && before(&["GROUPING"])
            || self.is(i, "OF") && before(&["MEMBER"])
            || self.is(i, "VARYING") && before(&["CHARACTER", "CHAR", "BIT"])
            || self.is_any(i, &["SYSTEM", "BERNOULLI"]) && before(&["TABLESAMPLE"])
            || self.is(i, "MATERIALIZED") && before(&["NOT"]) && i > 1 && self.is(i - 2, "AS")
            || self.is(i, "COLUMNS") && i > 0 && self.tokens[i - 1].kind == TokenKind::String
    }

    /// `CAST(a AS char(3))`, `a::numeric(9, 2)`, `… AS t(a, b)`, `(…) t(a, b)`.
    /// Behind a `)` no call can come, as for `OVER (…)`.
    fn is_type_or_alias(&self, i: usize) -> bool {
        let mut start = i;
        while start > 1 && self.is(start - 1, ".") {
            start -= 2;
        }
        let Some(before) = start.checked_sub(1) else {
            return false;
        };
        self.is_any(before, &["AS", ")"])
            || self.server == DriverKind::Postgres
                && self.is(before, ":")
                && before > 0
                && self.is(before - 1, ":")
    }

    /// `WITH x (a, b) AS (SELECT …)`. In PostgreSQL `f(1) AS (a int)` calls f.
    fn is_cte(&self, i: usize) -> bool {
        if i == 0 || !self.is_any(i - 1, &["WITH", "RECURSIVE", ","]) {
            return false;
        }
        let Some(close) = (i + 2..self.len()).find(|&n| self.is_any(n, &["(", ")"])) else {
            return false;
        };
        let mut next = close + 1;
        if !self.is(close, ")") || !self.is(next, "AS") {
            return false;
        }
        next += 1;
        next += usize::from(self.is(next, "NOT"));
        next += usize::from(self.is(next, "MATERIALIZED"));
        // A column can be called `values`.
        let query = self.is_any(next + 1, QUERY)
            && (!self.is(next + 1, "VALUES") || self.is_any(next + 2, &["(", "ROW"]));
        self.is(next, "(") && query
    }

    fn is_known(&self, i: usize) -> bool {
        let named = i > 0 && self.is(i - 1, ".")
            // MySQL can have a name that starts with a `$`.
            || self.touches_previous(i) && self.is_any(i - 1, &["$", "@"]);
        let bare = matches!(self.tokens[i].kind, TokenKind::Keyword | TokenKind::Word);
        if named || !bare {
            return false;
        }
        let name = self.text(i).to_ascii_lowercase();
        if self.server != DriverKind::Postgres {
            // With a space these are not built in, but a function of the user.
            if NO_SPACE.contains(&name.as_str()) && !self.touches_previous(i + 1) {
                return false;
            }
            // With an argument it sets what the next one gives.
            if name == "last_insert_id" {
                return self.is(i + 2, ")");
            }
        }
        lists(self.server)
            .iter()
            .any(|list| list.contains(&name.as_str()))
    }
}

/// What a query starts with.
const QUERY: &[&str] = &["SELECT", "WITH", "VALUES", "TABLE", "("];

/// Words no function can be called by, on any of the servers.
const RESERVED: &[&str] = &[
    "ALL",
    "AND",
    "AS",
    "BETWEEN",
    "CASE",
    "DISTINCT",
    "ELSE",
    "EXCEPT",
    "EXISTS",
    "FROM",
    "GROUP",
    "HAVING",
    "IN",
    "INTERSECT",
    "INTERVAL",
    "IS",
    "JOIN",
    "LIKE",
    "LIMIT",
    "NOT",
    "ON",
    "OR",
    "ROW",
    "SELECT",
    "THEN",
    "UNION",
    "USING",
    "VALUES",
    "WHEN",
    "WHERE",
    "WITH",
];

const MYSQL_RESERVED: &[&str] = &[
    "BINARY",
    "BY",
    "DECIMAL",
    "DIV",
    "INDEX",
    "KEY",
    "MATCH",
    "NUMERIC",
    "OVER",
    "PARTITION",
    "REGEXP",
    "RLIKE",
    "STRAIGHT_JOIN",
    "VARCHAR",
    "XOR",
];

const POSTGRES_RESERVED: &[&str] = &[
    "ANY",
    "ARRAY",
    "ASYMMETRIC",
    "ILIKE",
    "LATERAL",
    "OFFSET",
    "ONLY",
    "SOME",
    "SYMMETRIC",
    "TO",
];

/// Only built in without a space in front of the `(`, unless the server has
/// `IGNORE_SPACE`.
const NO_SPACE: &[&str] = &[
    "adddate",
    "bit_and",
    "bit_or",
    "bit_xor",
    "cast",
    "count",
    "curdate",
    "curtime",
    "date_add",
    "date_sub",
    "extract",
    "group_concat",
    "json_arrayagg",
    "json_objectagg",
    "max",
    "mid",
    "min",
    "now",
    "position",
    "session_user",
    "std",
    "stddev",
    "stddev_pop",
    "stddev_samp",
    "subdate",
    "substr",
    "substring",
    "sum",
    "sysdate",
    "system_user",
    "trim",
    "var_pop",
    "var_samp",
    "variance",
];

/// In MySQL and in MariaDB. Left out on purpose: what takes a lock, waits, or
/// changes the session (`GET_LOCK`, `SLEEP`, `BENCHMARK`, `NEXTVAL`, `SETVAL`),
/// and `FOUND_ROWS`, `ROW_COUNT` and `LOAD_FILE`.
#[rustfmt::skip]
const BOTH: &[&str] = &[
    // Groups and windows
    "avg", "bit_and", "bit_or", "bit_xor", "count", "cume_dist", "dense_rank", "first_value",
    "group_concat", "json_arrayagg", "json_objectagg", "lag", "last_value", "lead", "max", "min",
    "nth_value", "ntile", "percent_rank", "rank", "row_number", "std", "stddev", "stddev_pop",
    "stddev_samp", "sum", "var_pop", "var_samp", "variance",
    // Choosing and casts
    "cast", "coalesce", "convert", "default", "greatest", "if", "ifnull", "isnull", "least",
    "nullif",
    // Text
    "ascii", "bin", "bit_length", "char", "char_length", "character_length", "charset",
    "coercibility", "collation", "concat", "concat_ws", "elt", "export_set", "field",
    "find_in_set", "format", "format_bytes", "from_base64", "hex",
    "insert", "instr", "lcase", "left", "length", "locate", "lower", "lpad", "ltrim", "make_set", "mid", "oct", "octet_length", "ord",
    "position", "quote", "regexp_instr", "regexp_replace", "regexp_substr", "repeat", "replace",
    "reverse", "right", "rpad", "rtrim", "soundex", "space", "strcmp", "substr", "substring",
    "substring_index", "to_base64", "trim", "ucase", "unhex", "upper", "weight_string",
    // Numbers
    "abs", "acos", "asin", "atan", "atan2", "bit_count", "ceil", "ceiling", "conv", "cos", "cot",
    "crc32", "degrees", "exp", "floor", "ln", "log", "log10", "log2", "mod", "pi", "pow", "power",
    "radians", "rand", "round", "sign", "sin", "sqrt", "tan", "truncate",
    // Dates and times
    "adddate", "addtime", "convert_tz", "curdate", "current_date", "current_time",
    "current_timestamp", "curtime", "date", "date_add", "date_format", "date_sub", "datediff",
    "day", "dayname", "dayofmonth", "dayofweek", "dayofyear", "extract", "from_days",
    "from_unixtime", "get_format", "hour", "last_day", "localtime", "localtimestamp", "makedate",
    "maketime", "microsecond", "minute", "month", "monthname", "now", "period_add", "period_diff",
    "quarter", "sec_to_time", "second", "str_to_date", "subdate", "subtime", "sysdate", "time",
    "time_format", "time_to_sec", "timediff", "timestamp", "timestampadd", "timestampdiff",
    "to_days", "to_seconds", "unix_timestamp", "utc_date", "utc_time", "utc_timestamp", "week",
    "weekday", "weekofyear", "year", "yearweek",
    // JSON and XML
    "extractvalue", "json_array", "json_array_append", "json_array_insert", "json_contains",
    "json_contains_path", "json_depth", "json_extract", "json_insert", "json_keys", "json_length",
    "json_merge_patch", "json_merge_preserve", "json_object", "json_overlaps", "json_pretty", "json_quote",
    "json_remove", "json_replace", "json_schema_valid", "json_search", "json_set", "json_table",
    "json_type", "json_unquote", "json_valid", "json_value", "updatexml",
    // Hashes, addresses and packing
    "aes_decrypt", "aes_encrypt", "compress", "inet6_aton", "inet6_ntoa", "inet_aton",
    "inet_ntoa", "is_ipv4", "is_ipv4_compat", "is_ipv4_mapped", "is_ipv6", "md5", "random_bytes",
    "sha", "sha1", "sha2", "uncompress", "uncompressed_length", "uuid",
    // The session
    "connection_id", "current_role", "current_user", "database", "last_insert_id", "schema",
    "session_user", "system_user", "user", "version",
    // Places
    "linestring", "point", "polygon", "st_area", "st_asbinary", "st_asgeojson", "st_astext",
    "st_buffer", "st_centroid", "st_contains", "st_distance", "st_distance_sphere",
    "st_envelope", "st_equals", "st_geomfromgeojson", "st_geomfromtext", "st_geomfromwkb",
    "st_intersection", "st_intersects", "st_length", "st_overlaps",
    "st_srid", "st_touches", "st_union", "st_within", "st_x", "st_y",
];

#[rustfmt::skip]
const ONLY_MYSQL: &[&str] = &[
    "any_value", "bin_to_uuid", "grouping", "is_uuid", "json_storage_size", "regexp_like",
    "st_isvalid", "st_latitude", "st_longitude", "st_simplify", "st_transform", "uuid_to_bin",
];

#[rustfmt::skip]
const ONLY_MARIADB: &[&str] = &[
    "add_months", "chr", "json_compact", "json_detailed", "json_equals", "json_exists",
    "json_loose", "json_normalize", "json_query", "lengthb", "median", "natural_sort_key", "nvl",
    "nvl2", "percentile_cont", "percentile_disc", "sformat", "sys_guid", "to_char", "trim_oracle",
];

/// Left out on purpose: what the server itself marks as volatile (`nextval`,
/// `setval`, `set_config`, `pg_advisory_lock`, `lo_unlink`, `pg_sleep`,
/// `query_to_xml`, …), except for the few that only read.
#[rustfmt::skip]
const POSTGRES: &[&str] = &[
    // Groups and windows
    "any_value", "array_agg", "avg", "bit_and", "bit_or", "bit_xor", "bool_and", "bool_or",
    "corr", "count", "covar_pop", "covar_samp", "cume_dist", "dense_rank", "every", "first_value",
    "grouping", "json_agg", "json_object_agg", "jsonb_agg", "jsonb_object_agg", "lag",
    "last_value", "lead", "max", "min", "mode", "nth_value", "ntile", "percent_rank",
    "percentile_cont", "percentile_disc", "range_agg", "range_intersect_agg", "rank",
    "regr_avgx", "regr_avgy", "regr_count", "regr_intercept", "regr_r2", "regr_slope",
    "regr_sxx", "regr_sxy", "regr_syy", "row_number", "stddev", "stddev_pop", "stddev_samp",
    "string_agg", "sum", "var_pop", "var_samp", "variance", "xmlagg",
    // Choosing and casts
    "cast", "coalesce", "greatest", "least", "nullif", "num_nonnulls", "num_nulls", "pg_typeof",
    // Text
    "ascii", "bit_length", "btrim", "char_length", "character_length", "chr", "concat",
    "concat_ws", "convert_from", "convert_to", "decode", "encode", "format", "get_byte", "initcap",
    "left", "length", "lower", "lpad", "ltrim", "md5", "normalize", "octet_length", "overlay",
    "parse_ident", "position", "quote_ident", "quote_literal", "quote_nullable", "regexp_count",
    "regexp_instr", "regexp_like", "regexp_match", "regexp_matches", "regexp_replace",
    "regexp_split_to_array", "regexp_split_to_table", "regexp_substr", "repeat", "replace",
    "reverse", "right", "rpad", "rtrim", "sha224", "sha256", "sha384", "sha512", "split_part",
    "starts_with", "string_to_array", "string_to_table", "strpos", "substr", "substring",
    "to_ascii", "to_hex", "translate", "trim", "unistr", "upper",
    // Numbers
    "abs", "acos", "acosd", "acosh", "asin", "asind", "asinh", "atan", "atan2", "atan2d", "atand",
    "atanh", "cbrt", "ceil", "ceiling", "cos", "cosd", "cosh", "cot", "cotd", "degrees", "div",
    "exp", "factorial", "floor", "gcd", "lcm", "ln", "log", "log10", "min_scale", "mod", "pi",
    "pow", "power", "radians", "random", "round", "scale", "sign", "sin", "sind", "sinh", "sqrt",
    "tan", "tand", "tanh", "to_number", "trim_scale", "trunc", "width_bucket",
    // Dates and times
    "age", "clock_timestamp", "current_time", "current_timestamp", "date_add", "date_bin",
    "date_part", "date_subtract", "date_trunc", "extract", "isfinite", "justify_days",
    "justify_hours", "justify_interval", "localtime", "localtimestamp", "make_date",
    "make_interval", "make_time", "make_timestamp", "make_timestamptz", "now",
    "statement_timestamp", "timeofday", "timezone", "to_char", "to_date", "to_timestamp",
    "transaction_timestamp",
    // Casts that look like a call
    "bool", "box", "circle", "date", "float4", "float8", "int2", "int4", "int8", "text",
    // Arrays, ranges and sets of rows
    "array_append", "array_cat", "array_dims", "array_fill", "array_length", "array_lower",
    "array_ndims", "array_position", "array_positions", "array_prepend", "array_remove",
    "array_replace", "array_to_string", "array_upper", "cardinality", "daterange",
    "generate_series", "generate_subscripts", "int4range", "int8range", "isempty", "lower_inc",
    "lower_inf", "numrange", "range_merge", "trim_array", "tsrange", "tstzrange", "unnest",
    "upper_inc", "upper_inf", "enum_first", "enum_last", "enum_range",
    // JSON and XML
    "array_to_json", "json_array", "json_array_elements", "json_array_elements_text",
    "json_array_length", "json_arrayagg", "json_build_array", "json_build_object", "json_each",
    "json_each_text", "json_exists", "json_extract_path", "json_extract_path_text", "json_object",
    "json_object_keys", "json_objectagg", "json_populate_record", "json_populate_recordset",
    "json_query", "json_strip_nulls", "json_table", "json_to_record", "json_to_recordset",
    "json_typeof", "json_value", "jsonb_array_elements", "jsonb_array_elements_text",
    "jsonb_array_length", "jsonb_build_array", "jsonb_build_object", "jsonb_each",
    "jsonb_each_text", "jsonb_extract_path", "jsonb_extract_path_text", "jsonb_insert",
    "jsonb_object", "jsonb_object_keys", "jsonb_path_exists", "jsonb_path_match",
    "jsonb_path_query", "jsonb_path_query_array", "jsonb_path_query_first",
    "jsonb_populate_record", "jsonb_populate_recordset", "jsonb_pretty", "jsonb_set",
    "jsonb_set_lax", "jsonb_strip_nulls", "jsonb_to_record", "jsonb_to_recordset",
    "jsonb_typeof", "row_to_json", "to_json", "to_jsonb", "xmlcomment", "xmlconcat",
    "xmlelement", "xmlforest", "xpath", "xpath_exists",
    // Searching in text
    "numnode", "phraseto_tsquery", "plainto_tsquery", "querytree", "setweight", "strip",
    "to_tsquery", "to_tsvector", "ts_headline", "ts_rank", "ts_rank_cd", "tsvector_to_array",
    "websearch_to_tsquery",
    // Addresses, hashes and keys
    "abbrev", "broadcast", "family", "gen_random_uuid", "hashtext", "host", "hostmask",
    "inet_merge", "masklen", "netmask", "network", "set_masklen", "uuid_extract_timestamp",
    "uuid_extract_version",
    // The session and the catalog
    "col_description", "current_database", "current_schema", "current_schemas", "current_setting",
    "format_type", "has_column_privilege", "has_database_privilege", "has_function_privilege",
    "has_schema_privilege", "has_sequence_privilege", "has_table_privilege", "obj_description",
    "pg_backend_pid", "pg_blocking_pids", "pg_column_size", "pg_database_size", "pg_encoding_to_char",
    "pg_get_constraintdef", "pg_get_expr", "pg_get_function_arguments",
    "pg_get_function_identity_arguments", "pg_get_function_result", "pg_get_functiondef",
    "pg_get_indexdef", "pg_get_keywords", "pg_get_partkeydef", "pg_get_ruledef",
    "pg_get_serial_sequence", "pg_get_triggerdef", "pg_get_userbyid", "pg_get_viewdef",
    "pg_has_role", "pg_indexes_size", "pg_is_in_recovery", "pg_partition_tree",
    "pg_postmaster_start_time", "pg_relation_size", "pg_size_bytes", "pg_size_pretty",
    "pg_table_is_visible", "pg_table_size", "pg_tablespace_size", "pg_total_relation_size",
    "shobj_description", "to_regclass", "to_regproc", "to_regtype", "version",
];

#[cfg(test)]
mod tests {
    use super::*;
    use DriverKind::{MariaDb, MySql, Postgres};

    const ALL: [DriverKind; 3] = DriverKind::ALL;

    fn check(servers: &[DriverKind], known: bool, statements: &[&str]) {
        for server in servers {
            for sql in statements {
                assert_eq!(calls_only_known(*server, sql), known, "{server:?}: {sql}");
            }
        }
    }

    #[test]
    fn everyday_queries_call_only_known_functions() {
        check(
            &ALL,
            true,
            &[
                "SELECT * FROM t",
                "SELECT count(*), Sum(a), MAX(b) FROM t GROUP BY (c) HAVING (count(*) > 1)",
                "SELECT row_number() OVER (PARTITION BY a ORDER BY b) FROM t",
                "SELECT COALESCE(a, 'f(x)'), CASE (a) WHEN (1) THEN (2) ELSE (3) END FROM t",
                "SELECT * FROM t WHERE a IN (1, 2) AND (b OR NOT (c)) AND EXISTS (SELECT 1)",
                "SELECT * FROM t JOIN u USING (id) JOIN v ON (v.id = u.id) -- f(x)",
                "SELECT upper(a) /* f(x) */ FROM (SELECT a FROM t) x UNION (SELECT 1)",
                "WITH x(a) AS (SELECT 1), y (b, c) AS (VALUES (1, 2)) SELECT * FROM x, y",
                "WITH RECURSIVE x (a) AS (SELECT 1 UNION ALL (SELECT 2)) SELECT * FROM x",
                "SELECT * FROM (SELECT 1, 2) AS t(a, b)",
                "SELECT * FROM (SELECT 1, 2) t(a, b)",
                "SELECT CAST(a AS char(10)), cast(b AS decimal(10, 2)) FROM t",
                "SELECT a = ANY (SELECT b FROM u), json_object('a', 1) FROM t",
                "VALUES (1), (2)",
            ],
        );
        check(
            &[MySql, MariaDb],
            true,
            &[
                "SELECT IF(a, LEFT(b, 2), REPLACE(c, 'a', 'b')), `a`, @a FROM t",
                "SELECT DATE_FORMAT(NOW(), '%Y'), a DIV (2), INTERVAL (3) DAY + a FROM t",
                "SELECT * FROM t USE INDEX (a) WHERE MATCH (a) AGAINST ('x' IN BOOLEAN MODE)",
                "SELECT * FROM t PARTITION (p0, p1) WHERE a REGEXP ('x')",
                "SELECT * FROM JSON_TABLE('[]', '$[*]' COLUMNS (a INT PATH '$')) x",
                "SELECT GROUP_CONCAT(DISTINCT a ORDER BY b SEPARATOR ', ') FROM t",
                "SELECT LAST_INSERT_ID(), last_insert_id( ), DATABASE()",
            ],
        );
        check(
            &[MySql],
            true,
            &["SELECT ANY_VALUE(a), 1 MEMBER OF ('[1]') FROM t"],
        );
        check(&[MariaDb], true, &["SELECT NVL(a, 1), TO_CHAR(b) FROM t"]);
        check(
            &[Postgres],
            true,
            &[
                "SELECT a::numeric(10, 2), b::pg_catalog.varchar(3), c::character varying(9)",
                "SELECT string_agg(a, ',') FILTER (WHERE a > 1) FROM t",
                "SELECT percentile_cont(0.5) WITHIN GROUP (ORDER BY a) FROM t",
                "SELECT * FROM generate_series(1, 9) WITH ORDINALITY AS g(a, b)",
                "SELECT * FROM t, LATERAL (SELECT a = ANY (ARRAY[1])) x",
                "SELECT ARRAY(SELECT 1), a = ANY ('{1}'), a LIKE ANY (b) FROM ONLY (t)",
                "SELECT a FROM t GROUP BY GROUPING SETS ((a), ()) OFFSET (1)",
                "SELECT a FROM t GROUP BY ROLLUP (a)",
                "SELECT * FROM t TABLESAMPLE system (10) REPEATABLE (1)",
                "WITH x(a) AS NOT MATERIALIZED (SELECT 1) SELECT * FROM x",
                "WITH x AS MATERIALIZED (SELECT 1) SELECT DISTINCT ON (a) * FROM x",
                "SELECT extract(year FROM now()), date_trunc('day', a) at time zone 'UTC' FROM t",
            ],
        );
    }

    #[test]
    fn any_other_function_is_not_known() {
        check(
            &ALL,
            false,
            &[
                "SELECT schrijf(id) FROM t",
                "SELECT schrijf /* x */ (id) FROM t",
                "SELECT upper(schrijf(a)) FROM t",
                "SELECT * FROM t WHERE a IN (schrijf(1))",
                "SELECT * FROM t ORDER BY schrijf(a)",
                "WITH x(a) AS (SELECT schrijf(1)) SELECT * FROM x",
                "SELECT * FROM (SELECT schrijf(1)) AS x(a)",
                // Of someone's own, even with a name that is built in.
                "SELECT mine.upper(a) FROM t",
                "SELECT mine . upper(a) FROM t",
                "SELECT mine.exists(a) FROM t",
                "SELECT nextval('s')",
                "SELECT NEXTVAL(s) FROM t",
                "SELECT setval('s', 1), 2",
                "SELECT rollup(1) FROM t",
                "SELECT 1, sets(1) FROM t",
                "SELECT columns(1) FROM t",
                "SELECT a, system(1) FROM t",
            ],
        );
        check(
            &[MySql, MariaDb],
            false,
            &[
                "SELECT `upper`(a) FROM t",
                "SELECT \"upper\"(a) FROM t",
                "SELECT $upper(a), 1 FROM t",
                "SELECT 1upper(a) FROM t",
                "SELECT @a := @a + 1 FROM t",
                "SELECT @a:=1",
                "SELECT NEXT VALUE FOR s FROM t",
                "SELECT s.nextval FROM t",
                "SELECT s.`nextval` FROM t",
                "SELECT GET_LOCK('a', 1)",
                "SELECT SLEEP(1)",
                "SELECT LAST_INSERT_ID(a) FROM t",
                "SELECT BENCHMARK(9, 1)",
                // With a space this one is not the server's.
                "SELECT count (a) FROM t",
                "SELECT now/**/() FROM t",
                "SELECT any(1 + 1), 2 FROM t",
            ],
        );
        // The other server has these, so here they are someone's own.
        check(&[MariaDb], false, &["SELECT ANY_VALUE(a) FROM t"]);
        check(&[MySql], false, &["SELECT to_char(a) FROM t"]);
        check(
            &[Postgres],
            false,
            &[
                "SELECT \"upper\"(a) FROM t",
                "SELECT pg_advisory_lock(1)",
                "SELECT set_config('a', 'b', false)",
                "SELECT * FROM dblink('a', 'b') AS t(a int)",
                "SELECT * FROM t, mine(1) AS (a int, b text)",
                "SELECT * FROM t, mine(1) AS (values int)",
                "SELECT lo_unlink(1), pg_terminate_backend(1)",
                "SELECT query_to_xml('DELETE FROM t', true, true, '')",
                "SELECT if(a, 1, 2) FROM t",
                "SELECT a ::text, mine (a) FROM t",
            ],
        );
    }
}
