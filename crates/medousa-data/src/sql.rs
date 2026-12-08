use std::ops::ControlFlow;

use sqlparser::{
    ast::{Ident, Query, SetExpr, Statement, Visit, Visitor},
    dialect::Dialect,
    parser::Parser,
    tokenizer::Token,
};

use super::Error;

pub(super) fn qualified_name(name: &str, dialect: &dyn Dialect) -> Result<[Ident; 2], Error> {
    if name.len() > 2048 || name.contains('\0') {
        return Err(Error::InvalidRequest);
    }
    let mut parser = Parser::new(dialect)
        .try_with_sql(name)
        .map_err(|_| Error::InvalidRequest)?;
    let parsed = parser
        .parse_object_name(false)
        .map_err(|_| Error::InvalidRequest)?;
    if parser.peek_token().token != Token::EOF {
        return Err(Error::InvalidRequest);
    }
    let parts: [Ident; 2] = parsed.0.try_into().map_err(|_| Error::InvalidRequest)?;
    if parts.iter().any(|part| part.value.is_empty()) {
        return Err(Error::InvalidRequest);
    }
    Ok(parts)
}

pub(super) fn validate_select(
    sql: &str,
    dialect: &dyn Dialect,
    rejected: Error,
) -> Result<Box<Query>, Error> {
    if sql.trim().is_empty() || sql.len() > super::SQL_BYTES || sql.contains('\0') {
        return Err(Error::InvalidRequest);
    }
    let statements = Parser::new(dialect)
        .with_recursion_limit(48)
        .try_with_sql(sql)
        .and_then(|mut parser| parser.parse_statements())
        .map_err(|_| rejected)?;
    let Ok([Statement::Query(query)]) = <[Statement; 1]>::try_from(statements) else {
        return Err(rejected);
    };
    if query.visit(&mut SelectOnly).is_break() {
        return Err(rejected);
    }
    Ok(query)
}

struct SelectOnly;

impl Visitor for SelectOnly {
    type Break = ();

    fn pre_visit_query(&mut self, query: &Query) -> ControlFlow<()> {
        fn is_select(body: &SetExpr) -> bool {
            match body {
                SetExpr::Select(select) => select.into.is_none(),
                SetExpr::SetOperation { left, right, .. } => is_select(left) && is_select(right),
                SetExpr::Query(_) => true, // The visitor checks the inner query.
                _ => false,
            }
        }
        if query.locks.is_empty() && query.for_clause.is_none() && is_select(&query.body) {
            ControlFlow::Continue(())
        } else {
            ControlFlow::Break(())
        }
    }
}
