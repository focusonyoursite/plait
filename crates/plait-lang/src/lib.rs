//! plait-lang: Generic transactional pipeline-expression evaluator for `DomainKernel`.
//!
//! Syntax:
//!   stmt := ID '=' expr | expr
//!   expr := add_expr ('|' call)*
//!   call := ID '(' [arg (',' arg)*] ')'

use plait_kernel::{DomainKernel, EvalCtx, Observation, Session, Val};
use std::collections::HashMap;
use std::f64::consts::PI;

const MAX_PARSE_DEPTH: usize = 128;

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Ident(String),
    Num(f64),
    Str(String),
    LParen,
    RParen,
    LBracket,
    RBracket,
    Comma,
    Eq,
    Pipe,
    Plus,
    Minus,
    Star,
    Slash,
    Newline,
    Eof,
}

fn tokenize(src: &str) -> Result<Vec<(Tok, usize)>, String> {
    let mut out = Vec::new();
    let chars: Vec<char> = src.chars().collect();
    let mut i = 0;
    let mut line = 1usize;
    let mut depth = 0i32;

    while i < chars.len() {
        let c = chars[i];
        if c == ' ' || c == '\t' || c == '\r' {
            i += 1;
            continue;
        }
        if c == '\\' && i + 1 < chars.len() && chars[i + 1] == '\n' {
            i += 2;
            line += 1;
            continue;
        }
        if c == '#' {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }
        if c == '\n' {
            line += 1;
            i += 1;
            if depth == 0 {
                let mut k = i;
                while k < chars.len() {
                    if matches!(chars[k], ' ' | '\t' | '\r' | '\n') {
                        k += 1;
                    } else if chars[k] == '#' {
                        while k < chars.len() && chars[k] != '\n' {
                            k += 1;
                        }
                    } else {
                        break;
                    }
                }
                if k < chars.len() && chars[k] == '|' {
                    continue;
                }
                out.push((Tok::Newline, line));
            }
            continue;
        }
        match c {
            '(' => { depth += 1; out.push((Tok::LParen, line)); i += 1; }
            ')' => { depth -= 1; out.push((Tok::RParen, line)); i += 1; }
            '[' => { depth += 1; out.push((Tok::LBracket, line)); i += 1; }
            ']' => { depth -= 1; out.push((Tok::RBracket, line)); i += 1; }
            ',' => { out.push((Tok::Comma, line)); i += 1; }
            '=' => { out.push((Tok::Eq, line)); i += 1; }
            '|' => { out.push((Tok::Pipe, line)); i += 1; }
            '+' => { out.push((Tok::Plus, line)); i += 1; }
            '-' => { out.push((Tok::Minus, line)); i += 1; }
            '*' => { out.push((Tok::Star, line)); i += 1; }
            '/' => { out.push((Tok::Slash, line)); i += 1; }
            ';' => { out.push((Tok::Newline, line)); i += 1; }
            '"' | '\'' => {
                let q = c;
                i += 1;
                let mut s = String::new();
                while i < chars.len() && chars[i] != q {
                    if chars[i] == '\\' && i + 1 < chars.len() {
                        match chars[i + 1] {
                            'n' => s.push('\n'),
                            't' => s.push('\t'),
                            'r' => s.push('\r'),
                            '\\' => s.push('\\'),
                            '"' => s.push('"'),
                            '\'' => s.push('\''),
                            other => {
                                s.push('\\');
                                s.push(other);
                            }
                        }
                        i += 2;
                    } else {
                        s.push(chars[i]);
                        i += 1;
                    }
                }
                if i >= chars.len() {
                    return Err(format!("line {line}: unterminated string literal"));
                }
                i += 1;
                out.push((Tok::Str(s), line));
            }
            c if c.is_ascii_digit()
                || (c == '.' && i + 1 < chars.len() && chars[i + 1].is_ascii_digit()) =>
            {
                let start = i;
                while i < chars.len()
                    && (chars[i].is_ascii_digit()
                        || chars[i] == '.'
                        || chars[i] == 'e'
                        || chars[i] == 'E'
                        || ((chars[i] == '+' || chars[i] == '-')
                            && i > start
                            && (chars[i - 1] == 'e' || chars[i - 1] == 'E')))
                {
                    i += 1;
                }
                let s: String = chars[start..i].iter().collect();
                let v: f64 = s
                    .parse()
                    .map_err(|_| format!("line {line}: invalid number '{s}'"))?;
                out.push((Tok::Num(v), line));
            }
            c if c.is_ascii_alphabetic() || c == '_' => {
                let start = i;
                while i < chars.len() && (chars[i].is_ascii_alphanumeric() || chars[i] == '_') {
                    i += 1;
                }
                let s: String = chars[start..i].iter().collect();
                out.push((Tok::Ident(s), line));
            }
            _ => return Err(format!("line {line}: unexpected character '{c}'")),
        }
    }
    out.push((Tok::Eof, line));
    Ok(out)
}

fn check_finite(v: f64, ctx: &str) -> Result<f64, String> {
    if v.is_finite() {
        Ok(v)
    } else {
        Err(format!("{ctx}: non-finite numeric result ({v})"))
    }
}

struct Parser<'a, K: DomainKernel> {
    kernel: &'a K,
    toks: Vec<(Tok, usize)>,
    pos: usize,
    depth: usize,
    stmts: usize,
    session: &'a mut Session<K::Item>,
    vars: HashMap<String, Val<K::Item>>,
}

impl<'a, K: DomainKernel> Parser<'a, K> {
    fn enter(&mut self) -> Result<(), String> {
        self.depth += 1;
        if self.depth > MAX_PARSE_DEPTH {
            return Err(format!(
                "line {}: expression nesting exceeds limit ({MAX_PARSE_DEPTH})",
                self.line()
            ));
        }
        Ok(())
    }

    fn leave(&mut self) {
        self.depth = self.depth.saturating_sub(1);
    }

    fn peek(&self) -> &Tok {
        &self.toks[self.pos].0
    }

    fn line(&self) -> usize {
        self.toks[self.pos].1
    }

    fn bump(&mut self) -> Tok {
        let t = self.toks[self.pos].0.clone();
        if self.pos + 1 < self.toks.len() {
            self.pos += 1;
        }
        t
    }

    fn expect(&mut self, expected: &Tok) -> Result<(), String> {
        if self.peek() == expected {
            self.bump();
            Ok(())
        } else {
            Err(format!(
                "line {}: expected {expected:?}, got {:?}",
                self.line(),
                self.peek()
            ))
        }
    }

    fn run(&mut self) -> Result<(), String> {
        while !matches!(self.peek(), Tok::Eof) {
            while matches!(self.peek(), Tok::Newline) {
                self.bump();
            }
            if matches!(self.peek(), Tok::Eof) {
                break;
            }
            self.stmts += 1;
            let max_stmts = self.session.max_statements;
            if max_stmts > 0 && self.stmts > max_stmts {
                return Err(format!("script exceeds maximum statement limit ({max_stmts})"));
            }
            self.parse_stmt()?;
            while matches!(self.peek(), Tok::Newline) {
                self.bump();
            }
        }
        Ok(())
    }

    fn parse_stmt(&mut self) -> Result<(), String> {
        if let Tok::Ident(name) = self.peek().clone() {
            if self.pos + 1 < self.toks.len() && matches!(self.toks[self.pos + 1].0, Tok::Eq) {
                self.bump();
                self.bump();
                let val = self.parse_pipe()?;
                if let Val::Item(ref item) = val {
                    self.session
                        .set_item(name.clone(), item.clone())
                        .map_err(|e| e.to_string())?;
                }
                self.vars.insert(name, val);
                return Ok(());
            }
        }
        let val = self.parse_pipe()?;
        if let Val::Item(item) = val {
            if self.session.item_names().is_empty() {
                self.session
                    .set_item("result", item)
                    .map_err(|e| e.to_string())?;
            }
        }
        Ok(())
    }

    fn parse_pipe(&mut self) -> Result<Val<K::Item>, String> {
        self.enter()?;
        let res = (|| {
            let mut cur = self.parse_add()?;
            while matches!(self.peek(), Tok::Pipe) {
                self.bump();
                let line = self.line();
                let op_name = match self.bump() {
                    Tok::Ident(s) => s,
                    other => {
                        return Err(format!(
                            "line {line}: expected op name after '|', got {other:?}"
                        ))
                    }
                };
                let (pos_args, kw_args) = self.parse_call_args()?;
                let base = cur.as_item(&format!("line {line}: pipe into '{op_name}'"))?;
                let mut ctx = EvalCtx {
                    session: self.session,
                    line,
                };
                let next = self
                    .kernel
                    .apply_op(base, &op_name, &pos_args, &kw_args, &mut ctx)?;
                cur = Val::Item(next);
            }
            Ok(cur)
        })();
        self.leave();
        res
    }

    fn parse_add(&mut self) -> Result<Val<K::Item>, String> {
        let mut lhs = self.parse_mul()?;
        while matches!(self.peek(), Tok::Plus | Tok::Minus) {
            let op = self.bump();
            let rhs = self.parse_mul()?;
            let a = lhs.as_num("arithmetic")?;
            let b = rhs.as_num("arithmetic")?;
            let r = if op == Tok::Plus { a + b } else { a - b };
            lhs = Val::Num(check_finite(r, "arithmetic")?);
        }
        Ok(lhs)
    }

    fn parse_mul(&mut self) -> Result<Val<K::Item>, String> {
        let mut lhs = self.parse_unary()?;
        while matches!(self.peek(), Tok::Star | Tok::Slash) {
            let op = self.bump();
            let rhs = self.parse_unary()?;
            let a = lhs.as_num("arithmetic")?;
            let b = rhs.as_num("arithmetic")?;
            let r = if op == Tok::Star { a * b } else { a / b };
            lhs = Val::Num(check_finite(r, "arithmetic")?);
        }
        Ok(lhs)
    }

    fn parse_unary(&mut self) -> Result<Val<K::Item>, String> {
        self.enter()?;
        let res = if matches!(self.peek(), Tok::Minus) {
            self.bump();
            let v = self.parse_unary()?;
            Ok(Val::Num(-v.as_num("unary '-'")?))
        } else if matches!(self.peek(), Tok::Plus) {
            self.bump();
            self.parse_unary()
        } else {
            self.parse_atom()
        };
        self.leave();
        res
    }

    fn parse_atom(&mut self) -> Result<Val<K::Item>, String> {
        let line = self.line();
        match self.bump() {
            Tok::Num(n) => Ok(Val::Num(n)),
            Tok::Str(s) => Ok(Val::Str(s)),
            Tok::LParen => {
                if matches!(self.peek(), Tok::RParen) {
                    self.bump();
                    return Ok(Val::List(Vec::new()));
                }
                let first = self.parse_pipe()?;
                if matches!(self.peek(), Tok::Comma) {
                    let mut items = vec![first];
                    while matches!(self.peek(), Tok::Comma) {
                        self.bump();
                        if matches!(self.peek(), Tok::RParen) {
                            break;
                        }
                        items.push(self.parse_pipe()?);
                    }
                    self.expect(&Tok::RParen)?;
                    Ok(Val::List(items))
                } else {
                    self.expect(&Tok::RParen)?;
                    Ok(first)
                }
            }
            Tok::LBracket => {
                let mut items = Vec::new();
                while !matches!(self.peek(), Tok::RBracket | Tok::Eof) {
                    items.push(self.parse_pipe()?);
                    if matches!(self.peek(), Tok::Comma) {
                        self.bump();
                    } else {
                        break;
                    }
                }
                self.expect(&Tok::RBracket)?;
                Ok(Val::List(items))
            }
            Tok::Ident(id) => {
                if matches!(self.peek(), Tok::LParen) {
                    let (pos_args, kw_args) = self.parse_call_args()?;
                    return self.eval_call(&id, &pos_args, &kw_args, line);
                }
                match id.as_str() {
                    "true" | "True" => Ok(Val::Bool(true)),
                    "false" | "False" => Ok(Val::Bool(false)),
                    "pi" | "PI" => Ok(Val::Num(PI)),
                    _ => {
                        if let Some(v) = self.vars.get(&id) {
                            Ok(v.clone())
                        } else if let Ok(item) = self.session.get_item(&id) {
                            Ok(Val::Item((**item).clone()))
                        } else if self.kernel.is_keyword(&id) {
                            Ok(Val::Str(id))
                        } else {
                            Err(format!("line {line}: unknown identifier '{id}'"))
                        }
                    }
                }
            }
            other => Err(format!("line {line}: unexpected token {other:?}")),
        }
    }

    fn parse_call_args(&mut self) -> Result<(Vec<Val<K::Item>>, HashMap<String, Val<K::Item>>), String> {
        self.expect(&Tok::LParen)?;
        let mut pos_args = Vec::new();
        let mut kw_args = HashMap::new();
        while !matches!(self.peek(), Tok::RParen | Tok::Eof) {
            if let Tok::Ident(k) = self.peek().clone() {
                if self.pos + 1 < self.toks.len() && matches!(self.toks[self.pos + 1].0, Tok::Eq) {
                    self.bump();
                    self.bump();
                    let v = self.parse_pipe()?;
                    kw_args.insert(k, v);
                } else {
                    pos_args.push(self.parse_pipe()?);
                }
            } else {
                pos_args.push(self.parse_pipe()?);
            }
            if matches!(self.peek(), Tok::Comma) {
                self.bump();
            } else {
                break;
            }
        }
        self.expect(&Tok::RParen)?;
        Ok((pos_args, kw_args))
    }

    fn eval_call(
        &mut self,
        name: &str,
        pos: &[Val<K::Item>],
        kw: &HashMap<String, Val<K::Item>>,
        line: usize,
    ) -> Result<Val<K::Item>, String> {
        let ctx_label = format!("line {line}: {name}()");
        let num_arg = |idx: usize, key: &str| -> Result<f64, String> {
            if let Some(v) = kw.get(key) {
                return v.as_num(&ctx_label);
            }
            pos.get(idx)
                .ok_or_else(|| format!("{ctx_label}: missing argument '{key}'"))?
                .as_num(&ctx_label)
        };

        match name {
            "sqrt" => return Ok(Val::Num(check_finite(num_arg(0, "x")?.sqrt(), "sqrt")?)),
            "sin" => return Ok(Val::Num(check_finite(num_arg(0, "x")?.sin(), "sin")?)),
            "cos" => return Ok(Val::Num(check_finite(num_arg(0, "x")?.cos(), "cos")?)),
            "abs" => return Ok(Val::Num(num_arg(0, "x")?.abs())),
            "round" => return Ok(Val::Num(num_arg(0, "x")?.round())),
            "min" => return Ok(Val::Num(num_arg(0, "a")?.min(num_arg(1, "b")?))),
            "max" => return Ok(Val::Num(num_arg(0, "a")?.max(num_arg(1, "b")?))),
            "checkpoint" => {
                let tag = pos
                    .first()
                    .or_else(|| kw.get("tag"))
                    .or_else(|| kw.get("name"))
                    .ok_or_else(|| format!("{ctx_label}: missing tag"))?
                    .as_str(&ctx_label)?;
                self.session.checkpoint(tag);
                return Ok(Val::Bool(true));
            }
            "rollback" => {
                let tag = pos
                    .first()
                    .or_else(|| kw.get("tag"))
                    .or_else(|| kw.get("name"))
                    .ok_or_else(|| format!("{ctx_label}: missing tag"))?
                    .as_str(&ctx_label)?;
                self.session
                    .rollback(tag)
                    .map_err(|e| format!("{ctx_label}: {e}"))?;
                return Ok(Val::Bool(true));
            }
            "undo" => {
                self.session.undo().map_err(|e| format!("{ctx_label}: {e}"))?;
                return Ok(Val::Bool(true));
            }
            "del" | "remove" => {
                let target = pos
                    .first()
                    .or_else(|| kw.get("name"))
                    .ok_or_else(|| format!("{ctx_label}: missing item name"))?
                    .as_str(&ctx_label)?;
                self.session
                    .remove_item(target)
                    .map_err(|e| format!("{ctx_label}: {e}"))?;
                return Ok(Val::Bool(true));
            }
            _ => {}
        }

        if self.kernel.is_op(name) {
            if let Some(Val::Item(item)) = pos.first() {
                let mut ctx = EvalCtx {
                    session: self.session,
                    line,
                };
                let next = self
                    .kernel
                    .apply_op(item.clone(), name, &pos[1..], kw, &mut ctx)?;
                return Ok(Val::Item(next));
            }
        }

        let mut ctx = EvalCtx {
            session: self.session,
            line,
        };
        self.kernel.eval_ctor(name, pos, kw, &mut ctx)
    }
}

/// Evaluate a pipeline script transactionally against `session`.
/// On error, any partial mutations are rolled back automatically.
pub fn eval_script<K: DomainKernel>(
    kernel: &K,
    session: &mut Session<K::Item>,
    src: &str,
) -> Result<Observation, String> {
    let prev = session.summaries();
    session.take_notes();
    session.push_undo();

    let toks = match tokenize(src) {
        Ok(t) => t,
        Err(e) => {
            let _ = session.undo();
            return Err(e);
        }
    };

    let mut parser = Parser {
        kernel,
        toks,
        pos: 0,
        depth: 0,
        stmts: 0,
        session,
        vars: HashMap::new(),
    };

    match parser.run() {
        Ok(()) => Ok(session.observe(0.0, Some(&prev))),
        Err(e) => {
            let _ = session.undo();
            Err(e)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use plait_kernel::{DomainItem, ExportOpts};
    use serde_json::{json, Value};

    #[derive(Debug, Clone)]
    struct BoxVal(f64);

    impl DomainItem for BoxVal {
        fn invariants(&self) -> Value {
            json!({ "val": self.0 })
        }
        fn summary(&self) -> String {
            format!("val={:.2}", self.0)
        }
        fn is_valid(&self) -> bool {
            self.0.is_finite() && self.0 > 0.0
        }
    }

    struct MathKernel;

    impl DomainKernel for MathKernel {
        type Item = BoxVal;

        fn name(&self) -> &'static str { "math" }
        fn spec(&self) -> &'static str { "num(x) | add(d) | mul(k)" }
        fn spec_gbnf(&self) -> &'static str { "root ::= expr" }
        fn spec_topic(&self, _: &str) -> Result<&'static str, String> { Ok("math") }
        fn is_op(&self, name: &str) -> bool { matches!(name, "add" | "mul") }
        fn is_keyword(&self, id: &str) -> bool { matches!(id, "x" | "center") }

        fn eval_ctor(
            &self,
            name: &str,
            pos: &[Val<Self::Item>],
            kw: &HashMap<String, Val<Self::Item>>,
            _ctx: &mut EvalCtx<'_, Self::Item>,
        ) -> Result<Val<Self::Item>, String> {
            match name {
                "num" => {
                    let v = kw.get("v").or(pos.first()).ok_or("missing v")?.as_num("num")?;
                    Ok(Val::Item(BoxVal(v)))
                }
                _ => Err(format!("unknown ctor '{name}'")),
            }
        }

        fn apply_op(
            &self,
            item: Self::Item,
            op: &str,
            pos: &[Val<Self::Item>],
            _kw: &HashMap<String, Val<Self::Item>>,
            _ctx: &mut EvalCtx<'_, Self::Item>,
        ) -> Result<Self::Item, String> {
            let d = pos.first().ok_or("missing arg")?.as_num(op)?;
            match op {
                "add" => Ok(BoxVal(item.0 + d)),
                "mul" => Ok(BoxVal(item.0 * d)),
                _ => Err(format!("unknown op '{op}'")),
            }
        }

        fn export_bytes(
            &self,
            session: &Session<Self::Item>,
            _format: &str,
            target: Option<&str>,
            _opts: &ExportOpts,
        ) -> Result<Vec<u8>, String> {
            let (_, it) = session.resolve_target(target).map_err(|e| e.to_string())?;
            Ok(it.summary().into_bytes())
        }
    }

    #[test]
    fn test_eval_pipeline_functional_and_rollback() {
        let mut s = Session::new();
        let obs = eval_script(
            &MathKernel,
            &mut s,
            "# calc\nx = num(sqrt(4)) | add(3)\ny = mul(x, 2)\n",
        )
        .unwrap();
        assert!(obs.ok);
        assert_eq!(s.get_item("y").unwrap().0, 10.0);

        let err = eval_script(&MathKernel, &mut s, "z = num(5)\nbad = bogus(1)").unwrap_err();
        assert!(err.contains("unknown ctor"));
        assert!(s.get_item("z").is_err());
        assert_eq!(s.item_names(), vec!["x", "y"]);
    }

    #[test]
    fn test_statement_limit_and_string_escapes() {
        let mut s = Session::new();
        s.max_statements = 2;
        assert!(eval_script(&MathKernel, &mut s, "a = num(1)\nb = num(2)\nc = num(3)").is_err());

        s.max_statements = 100;
        let obs = eval_script(&MathKernel, &mut s, "t = \"a\\\"b\\\\c\"\na = num(1)").unwrap();
        assert!(obs.ok);
    }
}
