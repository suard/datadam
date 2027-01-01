//! Small SQL tokenizer: used for syntax highlighting and to find the statement
//! under the cursor (Ctrl+Enter, like in DBeaver).

mod again;
mod changes;
mod guard;
mod keywords;
mod lexer;
mod parts;
mod split;
#[cfg(test)]
mod testing;
mod tokens;
mod transactions;

use super::{Dialect, DriverKind};

pub use again::{can_limit_rows, can_read_again};
pub use changes::{changes_data, changes_tables, may_change_database};
pub use guard::{is_unbounded_write, is_write};
pub(crate) use lexer::Lexer;
pub use split::{split_statements, statement_at};
pub use tokens::{
    LexState, Token, TokenKind, ends_in_line_comment, on_one_line, tokenize, tokenize_line,
};
pub use transactions::{
    TxEffect, cannot_commit, configures_transactions, may_have_committed, needs_transaction,
    transaction_effect,
};
