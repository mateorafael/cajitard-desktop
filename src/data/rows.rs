//! Kotlin `Db.query/one/scalarLong` with name-addressed rows, so the Android SQL ports verbatim.
use anyhow::Result;
use rusqlite::types::Value;
use rusqlite::{Connection, Params};
use std::collections::HashMap;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Row(pub HashMap<String, Value>);
impl Row {
    pub fn str(&self, k: &str) -> Option<String> {
        match self.0.get(k)? { Value::Text(s) => Some(s.clone()), Value::Integer(i) => Some(i.to_string()), Value::Real(f) => Some(f.to_string()), _ => None }
    }
    pub fn long(&self, k: &str) -> Option<i64> {
        match self.0.get(k)? { Value::Integer(i) => Some(*i), Value::Real(f) => Some(*f as i64), Value::Text(s) => s.parse().ok(), _ => None }
    }
    pub fn l(&self, k: &str) -> i64 { self.long(k).unwrap_or(0) }
    pub fn s(&self, k: &str) -> String { self.str(k).unwrap_or_default() }
}

pub fn query<P: Params>(c: &Connection, sql: &str, p: P) -> Result<Vec<Row>> {
    let mut st = c.prepare(sql)?;
    let names: Vec<String> = st.column_names().iter().map(|s| s.to_string()).collect();
    let mut rows = st.query(p)?;
    let mut out = vec![];
    while let Some(r) = rows.next()? {
        let mut m = HashMap::new();
        for (i, n) in names.iter().enumerate() { m.insert(n.clone(), r.get::<_, Value>(i)?); }
        out.push(Row(m));
    }
    Ok(out)
}
pub fn one<P: Params>(c: &Connection, sql: &str, p: P) -> Result<Option<Row>> { Ok(query(c, sql, p)?.into_iter().next()) }
pub fn scalar<P: Params>(c: &Connection, sql: &str, p: P) -> Result<i64> {
    Ok(c.query_row(sql, p, |r| r.get::<_, Option<i64>>(0))?.unwrap_or(0))
}
