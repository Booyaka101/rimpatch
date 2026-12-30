use std::collections::HashSet;
use std::fmt;

use crate::xml_dom::{Document, NodeId, NodeKind};

#[derive(Debug, Clone)]
pub struct BadXPath {
    pub expression: String,
    pub message: String,
}

impl BadXPath {
    pub fn new(expression: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            expression: expression.into(),
            message: message.into(),
        }
    }
}

impl fmt::Display for BadXPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for BadXPath {}

/// Split an XPath on top-level '|', ignoring separators inside quotes or brackets.
pub fn split_union(expression: &str) -> Vec<String> {
    let mut branches = Vec::new();
    let mut depth = 0i32;
    let mut quote: Option<char> = None;
    let mut current = String::new();

    for ch in expression.chars() {
        if let Some(q) = quote {
            current.push(ch);
            if ch == q {
                quote = None;
            }
            continue;
        }
        if ch == '\'' || ch == '"' {
            quote = Some(ch);
            current.push(ch);
            continue;
        }
        if ch == '[' || ch == '(' {
            depth += 1;
        } else if ch == ']' || ch == ')' {
            depth -= 1;
        }
        if ch == '|' && depth == 0 {
            branches.push(std::mem::take(&mut current));
            continue;
        }
        current.push(ch);
    }
    branches.push(current);
    branches
}

/// Rewrite an xpath so it evaluates from the document node, matching XmlDocument.SelectNodes.
pub fn to_document_context(expression: &str) -> String {
    let mut rewritten = Vec::new();
    for branch in split_union(expression) {
        let stripped = branch.trim();
        if stripped.is_empty() {
            rewritten.push(branch);
            continue;
        }
        if stripped.starts_with('/') || stripped.starts_with('(') {
            rewritten.push(stripped.to_string());
        } else if stripped == "." {
            rewritten.push("/".to_string());
        } else if let Some(rest) = stripped.strip_prefix(".//") {
            rewritten.push(format!("//{rest}"));
        } else if let Some(rest) = stripped.strip_prefix("./") {
            rewritten.push(format!("/{rest}"));
        } else if stripped.starts_with("..") {
            rewritten.push(stripped.to_string());
        } else {
            rewritten.push(format!("/{stripped}"));
        }
    }
    rewritten.join(" | ")
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum XPathItem {
    Node(NodeId),
    Attr {
        owner: NodeId,
        name: String,
        value: String,
    },
    Scalar,
}

impl XPathItem {
    pub fn as_element(&self, doc: &Document) -> Option<NodeId> {
        match self {
            XPathItem::Node(id) if doc.is_element(*id) => Some(*id),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
pub enum XPathValue {
    NodeSet(Vec<XPathItem>),
    Bool(bool),
    Number(f64),
    String(String),
}

#[derive(Debug, Clone, PartialEq)]
enum Token {
    Slash,
    DoubleSlash,
    Pipe,
    Plus,
    Minus,
    Star,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
    Div,
    Mod,
    LParen,
    RParen,
    LBracket,
    RBracket,
    Dot,
    DotDot,
    At,
    Comma,
    DoubleColon,
    Number(f64),
    Literal(String),
    Name(String),
    WildcardPrefix(String),
    WildcardAny,
}

impl Token {
    fn is_operator_context_prev(&self) -> bool {
        matches!(
            self,
            Token::At
                | Token::DoubleColon
                | Token::LParen
                | Token::LBracket
                | Token::Comma
                | Token::Slash
                | Token::DoubleSlash
                | Token::Pipe
                | Token::Plus
                | Token::Minus
                | Token::Star
                | Token::Eq
                | Token::Ne
                | Token::Lt
                | Token::Le
                | Token::Gt
                | Token::Ge
                | Token::And
                | Token::Or
                | Token::Div
                | Token::Mod
        )
    }
}

fn tokenize(input: &str) -> Result<Vec<Token>, String> {
    let bytes = input.as_bytes();
    let mut i = 0usize;
    let mut tokens: Vec<Token> = Vec::new();

    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }

        let expect_operator = tokens
            .last()
            .is_some_and(|prev| !prev.is_operator_context_prev());

        match b {
            b'/' => {
                if i + 1 < bytes.len() && bytes[i + 1] == b'/' {
                    tokens.push(Token::DoubleSlash);
                    i += 2;
                } else {
                    tokens.push(Token::Slash);
                    i += 1;
                }
            }
            b'|' => {
                tokens.push(Token::Pipe);
                i += 1;
            }
            b'+' => {
                tokens.push(Token::Plus);
                i += 1;
            }
            b'-' => {
                tokens.push(Token::Minus);
                i += 1;
            }
            b'=' => {
                tokens.push(Token::Eq);
                i += 1;
            }
            b'!' => {
                if i + 1 < bytes.len() && bytes[i + 1] == b'=' {
                    tokens.push(Token::Ne);
                    i += 2;
                } else {
                    return Err("unexpected '!' in XPath".to_string());
                }
            }
            b'<' => {
                if i + 1 < bytes.len() && bytes[i + 1] == b'=' {
                    tokens.push(Token::Le);
                    i += 2;
                } else {
                    tokens.push(Token::Lt);
                    i += 1;
                }
            }
            b'>' => {
                if i + 1 < bytes.len() && bytes[i + 1] == b'=' {
                    tokens.push(Token::Ge);
                    i += 2;
                } else {
                    tokens.push(Token::Gt);
                    i += 1;
                }
            }
            b'(' => {
                tokens.push(Token::LParen);
                i += 1;
            }
            b')' => {
                tokens.push(Token::RParen);
                i += 1;
            }
            b'[' => {
                tokens.push(Token::LBracket);
                i += 1;
            }
            b']' => {
                tokens.push(Token::RBracket);
                i += 1;
            }
            b'@' => {
                tokens.push(Token::At);
                i += 1;
            }
            b',' => {
                tokens.push(Token::Comma);
                i += 1;
            }
            b':' => {
                if i + 1 < bytes.len() && bytes[i + 1] == b':' {
                    tokens.push(Token::DoubleColon);
                    i += 2;
                } else {
                    return Err("unexpected ':' in XPath".to_string());
                }
            }
            b'*' => {
                if expect_operator {
                    tokens.push(Token::Star);
                } else {
                    tokens.push(Token::WildcardAny);
                }
                i += 1;
            }
            b'.' => {
                if i + 1 < bytes.len() && bytes[i + 1] == b'.' {
                    tokens.push(Token::DotDot);
                    i += 2;
                } else if i + 1 < bytes.len() && bytes[i + 1].is_ascii_digit() {
                    let start = i;
                    i += 1;
                    while i < bytes.len() && bytes[i].is_ascii_digit() {
                        i += 1;
                    }
                    let num: f64 = input[start..i]
                        .parse()
                        .map_err(|_| format!("invalid number {}", &input[start..i]))?;
                    tokens.push(Token::Number(num));
                } else {
                    tokens.push(Token::Dot);
                    i += 1;
                }
            }
            b'\'' | b'"' => {
                let quote = b;
                i += 1;
                let start = i;
                while i < bytes.len() && bytes[i] != quote {
                    i += 1;
                }
                if i >= bytes.len() {
                    return Err("unterminated string literal".to_string());
                }
                tokens.push(Token::Literal(input[start..i].to_string()));
                i += 1;
            }
            b'0'..=b'9' => {
                let start = i;
                while i < bytes.len() && bytes[i].is_ascii_digit() {
                    i += 1;
                }
                if i < bytes.len() && bytes[i] == b'.' {
                    i += 1;
                    while i < bytes.len() && bytes[i].is_ascii_digit() {
                        i += 1;
                    }
                }
                let num: f64 = input[start..i]
                    .parse()
                    .map_err(|_| format!("invalid number {}", &input[start..i]))?;
                tokens.push(Token::Number(num));
            }
            _ => {
                let rest = &input[i..];
                let first = rest.chars().next().ok_or("unexpected end of XPath")?;
                if !is_name_start(first) {
                    return Err(format!("unexpected character '{first}' in XPath"));
                }
                let start = i;
                let mut len = first.len_utf8();
                for ch in rest[len..].chars() {
                    if is_name_char(ch) {
                        len += ch.len_utf8();
                    } else {
                        break;
                    }
                }
                i += len;
                let ident = &input[start..i];

                // Check for QName (`prefix:local` or `prefix:*`) unless followed by `::`
                if i < bytes.len() && bytes[i] == b':' {
                    if i + 1 < bytes.len() && bytes[i + 1] == b':' {
                        tokens.push(Token::Name(ident.to_string()));
                        continue;
                    }
                    i += 1;
                    if i < bytes.len() && bytes[i] == b'*' {
                        i += 1;
                        tokens.push(Token::WildcardPrefix(ident.to_string()));
                        continue;
                    }
                    let local_rest = &input[i..];
                    let local_first = local_rest
                        .chars()
                        .next()
                        .ok_or("expected local name after ':'")?;
                    if !is_name_start(local_first) {
                        return Err("invalid local name after ':'".to_string());
                    }
                    let mut local_len = local_first.len_utf8();
                    for ch in local_rest[local_len..].chars() {
                        if is_name_char(ch) {
                            local_len += ch.len_utf8();
                        } else {
                            break;
                        }
                    }
                    i += local_len;
                    tokens.push(Token::Name(input[start..i].to_string()));
                    continue;
                }

                if expect_operator {
                    match ident {
                        "and" => tokens.push(Token::And),
                        "or" => tokens.push(Token::Or),
                        "div" => tokens.push(Token::Div),
                        "mod" => tokens.push(Token::Mod),
                        _ => tokens.push(Token::Name(ident.to_string())),
                    }
                } else {
                    tokens.push(Token::Name(ident.to_string()));
                }
            }
        }
    }

    Ok(tokens)
}

fn is_name_start(ch: char) -> bool {
    ch.is_alphabetic() || ch == '_'
}

fn is_name_char(ch: char) -> bool {
    ch.is_alphanumeric() || matches!(ch, '_' | '-' | '.')
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Axis {
    Child,
    Descendant,
    DescendantOrSelf,
    Parent,
    Ancestor,
    AncestorOrSelf,
    FollowingSibling,
    PrecedingSibling,
    Following,
    Preceding,
    Attribute,
    Current,
    Namespace,
}

impl Axis {
    fn from_name(name: &str) -> Option<Self> {
        match name {
            "child" => Some(Self::Child),
            "descendant" => Some(Self::Descendant),
            "descendant-or-self" => Some(Self::DescendantOrSelf),
            "parent" => Some(Self::Parent),
            "ancestor" => Some(Self::Ancestor),
            "ancestor-or-self" => Some(Self::AncestorOrSelf),
            "following-sibling" => Some(Self::FollowingSibling),
            "preceding-sibling" => Some(Self::PrecedingSibling),
            "following" => Some(Self::Following),
            "preceding" => Some(Self::Preceding),
            "attribute" => Some(Self::Attribute),
            "self" => Some(Self::Current),
            "namespace" => Some(Self::Namespace),
            _ => None,
        }
    }

    fn is_reverse(self) -> bool {
        matches!(
            self,
            Self::Ancestor | Self::AncestorOrSelf | Self::PrecedingSibling | Self::Preceding
        )
    }
}

#[derive(Debug, Clone)]
enum NodeTest {
    Any,
    Name(String),
    PrefixWildcard(String),
    Node,
    Container,
    Text,
    Comment,
    ProcessingInstruction(Option<String>),
}

#[derive(Debug, Clone)]
struct Step {
    axis: Axis,
    test: NodeTest,
    predicates: Vec<Expr>,
}

#[derive(Debug, Clone, Copy)]
enum BinOp {
    Or,
    And,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    Add,
    Sub,
    Mul,
    Div,
    Mod,
}

#[derive(Debug, Clone)]
enum Expr {
    LocationPath {
        absolute: bool,
        steps: Vec<Step>,
    },
    Filter {
        primary: Box<Expr>,
        predicates: Vec<Expr>,
        trailing: Vec<Step>,
    },
    Union(Box<Expr>, Box<Expr>),
    Binary(BinOp, Box<Expr>, Box<Expr>),
    Neg(Box<Expr>),
    Number(f64),
    Literal(String),
    FunctionCall {
        name: String,
        args: Vec<Expr>,
    },
}

#[derive(Debug, Clone)]
pub struct CompiledXPath(Expr);

struct Parser {
    tokens: Vec<Token>,
    pos: usize,
}

impl Parser {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.pos)
    }

    fn peek_n(&self, offset: usize) -> Option<&Token> {
        self.tokens.get(self.pos + offset)
    }

    fn next(&mut self) -> Option<Token> {
        if self.pos < self.tokens.len() {
            let tok = self.tokens[self.pos].clone();
            self.pos += 1;
            Some(tok)
        } else {
            None
        }
    }

    fn expect(&mut self, expected: &Token) -> Result<(), String> {
        match self.next() {
            Some(ref tok) if tok == expected => Ok(()),
            Some(other) => Err(format!("expected {expected:?}, got {other:?}")),
            None => Err(format!("expected {expected:?}, got end of expression")),
        }
    }

    fn parse_expr(&mut self) -> Result<Expr, String> {
        self.parse_binary(1)
    }

    fn peek_binop(&self) -> Option<(BinOp, u8)> {
        match self.peek()? {
            Token::Or => Some((BinOp::Or, 1)),
            Token::And => Some((BinOp::And, 2)),
            Token::Eq => Some((BinOp::Eq, 3)),
            Token::Ne => Some((BinOp::Ne, 3)),
            Token::Lt => Some((BinOp::Lt, 4)),
            Token::Le => Some((BinOp::Le, 4)),
            Token::Gt => Some((BinOp::Gt, 4)),
            Token::Ge => Some((BinOp::Ge, 4)),
            Token::Plus => Some((BinOp::Add, 5)),
            Token::Minus => Some((BinOp::Sub, 5)),
            Token::Star => Some((BinOp::Mul, 6)),
            Token::Div => Some((BinOp::Div, 6)),
            Token::Mod => Some((BinOp::Mod, 6)),
            _ => None,
        }
    }

    fn parse_binary(&mut self, min_prec: u8) -> Result<Expr, String> {
        let mut lhs = self.parse_unary()?;
        while let Some((op, prec)) = self.peek_binop() {
            if prec < min_prec {
                break;
            }
            self.next();
            let rhs = self.parse_binary(prec + 1)?;
            lhs = Expr::Binary(op, Box::new(lhs), Box::new(rhs));
        }
        Ok(lhs)
    }

    fn parse_unary(&mut self) -> Result<Expr, String> {
        if self.peek() == Some(&Token::Minus) {
            self.next();
            let inner = self.parse_unary()?;
            return Ok(Expr::Neg(Box::new(inner)));
        }
        self.parse_union()
    }

    fn parse_union(&mut self) -> Result<Expr, String> {
        let mut lhs = self.parse_path()?;
        while self.peek() == Some(&Token::Pipe) {
            self.next();
            let rhs = self.parse_path()?;
            lhs = Expr::Union(Box::new(lhs), Box::new(rhs));
        }
        Ok(lhs)
    }

    fn is_primary_start(&self) -> bool {
        match self.peek() {
            Some(Token::LParen) | Some(Token::Literal(_)) | Some(Token::Number(_)) => true,
            Some(Token::Name(name)) => {
                self.peek_n(1) == Some(&Token::LParen) && !is_node_type_name(name)
            }
            _ => false,
        }
    }

    fn parse_path(&mut self) -> Result<Expr, String> {
        if self.is_primary_start() {
            let primary = self.parse_primary()?;
            let mut predicates = Vec::new();
            while self.peek() == Some(&Token::LBracket) {
                predicates.push(self.parse_predicate()?);
            }
            let mut trailing = Vec::new();
            match self.peek() {
                Some(Token::Slash) => {
                    self.next();
                    trailing.extend(self.parse_relative_steps()?);
                }
                Some(Token::DoubleSlash) => {
                    self.next();
                    push_double_slash_steps(&mut trailing, self.parse_relative_steps()?);
                }
                _ => {
                    if predicates.is_empty() {
                        return Ok(primary);
                    }
                }
            }
            return Ok(Expr::Filter {
                primary: Box::new(primary),
                predicates,
                trailing,
            });
        }
        self.parse_location_path()
    }

    fn parse_primary(&mut self) -> Result<Expr, String> {
        match self.next() {
            Some(Token::LParen) => {
                let inner = self.parse_expr()?;
                self.expect(&Token::RParen)?;
                Ok(inner)
            }
            Some(Token::Literal(s)) => Ok(Expr::Literal(s)),
            Some(Token::Number(n)) => Ok(Expr::Number(n)),
            Some(Token::Name(name)) => {
                self.expect(&Token::LParen)?;
                let mut args = Vec::new();
                if self.peek() != Some(&Token::RParen) {
                    loop {
                        args.push(self.parse_expr()?);
                        if self.peek() == Some(&Token::Comma) {
                            self.next();
                        } else {
                            break;
                        }
                    }
                }
                self.expect(&Token::RParen)?;
                Ok(Expr::FunctionCall { name, args })
            }
            other => Err(format!("expected primary expression, got {other:?}")),
        }
    }

    fn parse_location_path(&mut self) -> Result<Expr, String> {
        match self.peek() {
            Some(Token::Slash) => {
                self.next();
                if self.can_start_step() {
                    let steps = self.parse_relative_steps()?;
                    Ok(Expr::LocationPath {
                        absolute: true,
                        steps,
                    })
                } else {
                    Ok(Expr::LocationPath {
                        absolute: true,
                        steps: Vec::new(),
                    })
                }
            }
            Some(Token::DoubleSlash) => {
                self.next();
                let mut steps = Vec::new();
                push_double_slash_steps(&mut steps, self.parse_relative_steps()?);
                Ok(Expr::LocationPath {
                    absolute: true,
                    steps,
                })
            }
            _ => {
                let steps = self.parse_relative_steps()?;
                Ok(Expr::LocationPath {
                    absolute: false,
                    steps,
                })
            }
        }
    }

    fn can_start_step(&self) -> bool {
        matches!(
            self.peek(),
            Some(
                Token::Dot
                    | Token::DotDot
                    | Token::At
                    | Token::WildcardAny
                    | Token::WildcardPrefix(_)
                    | Token::Name(_)
            )
        )
    }

    fn parse_relative_steps(&mut self) -> Result<Vec<Step>, String> {
        let mut steps = vec![self.parse_step()?];
        loop {
            match self.peek() {
                Some(Token::Slash) => {
                    self.next();
                    steps.push(self.parse_step()?);
                }
                Some(Token::DoubleSlash) => {
                    self.next();
                    let next_step = self.parse_step()?;
                    push_double_slash_step(&mut steps, next_step);
                }
                _ => break,
            }
        }
        Ok(steps)
    }

    fn parse_step(&mut self) -> Result<Step, String> {
        match self.peek() {
            Some(Token::Dot) => {
                self.next();
                let predicates = self.parse_predicates()?;
                return Ok(Step {
                    axis: Axis::Current,
                    test: NodeTest::Node,
                    predicates,
                });
            }
            Some(Token::DotDot) => {
                self.next();
                let predicates = self.parse_predicates()?;
                return Ok(Step {
                    axis: Axis::Parent,
                    test: NodeTest::Node,
                    predicates,
                });
            }
            _ => {}
        }

        let axis = if self.peek() == Some(&Token::At) {
            self.next();
            Axis::Attribute
        } else if let Some(Token::Name(axis_name)) = self.peek() {
            if self.peek_n(1) == Some(&Token::DoubleColon) {
                let axis_str = axis_name.clone();
                self.next();
                self.next();
                Axis::from_name(&axis_str).ok_or_else(|| format!("unknown axis '{axis_str}'"))?
            } else {
                Axis::Child
            }
        } else {
            Axis::Child
        };

        let test = self.parse_node_test()?;
        let predicates = self.parse_predicates()?;
        Ok(Step {
            axis,
            test,
            predicates,
        })
    }

    fn parse_node_test(&mut self) -> Result<NodeTest, String> {
        match self.next() {
            Some(Token::WildcardAny) => Ok(NodeTest::Any),
            Some(Token::WildcardPrefix(prefix)) => Ok(NodeTest::PrefixWildcard(prefix)),
            Some(Token::Name(name)) => {
                if self.peek() == Some(&Token::LParen) && is_node_type_name(&name) {
                    self.next();
                    let arg = if name == "processing-instruction" {
                        if let Some(Token::Literal(lit)) = self.peek() {
                            let s = lit.clone();
                            self.next();
                            Some(s)
                        } else {
                            None
                        }
                    } else {
                        None
                    };
                    self.expect(&Token::RParen)?;
                    match name.as_str() {
                        "node" => Ok(NodeTest::Node),
                        "text" => Ok(NodeTest::Text),
                        "comment" => Ok(NodeTest::Comment),
                        "processing-instruction" => Ok(NodeTest::ProcessingInstruction(arg)),
                        _ => unreachable!(),
                    }
                } else {
                    Ok(NodeTest::Name(name))
                }
            }
            other => Err(format!("expected node test, got {other:?}")),
        }
    }

    fn parse_predicates(&mut self) -> Result<Vec<Expr>, String> {
        let mut preds = Vec::new();
        while self.peek() == Some(&Token::LBracket) {
            preds.push(self.parse_predicate()?);
        }
        Ok(preds)
    }

    fn parse_predicate(&mut self) -> Result<Expr, String> {
        self.expect(&Token::LBracket)?;
        let expr = self.parse_expr()?;
        self.expect(&Token::RBracket)?;
        Ok(expr)
    }
}

fn is_node_type_name(name: &str) -> bool {
    matches!(name, "node" | "text" | "comment" | "processing-instruction")
}

fn expr_is_position_sensitive(expr: &Expr) -> bool {
    match expr {
        Expr::Number(_) | Expr::Neg(_) => true,
        Expr::FunctionCall { name, args } => {
            matches!(
                name.as_str(),
                "position"
                    | "last"
                    | "number"
                    | "count"
                    | "sum"
                    | "floor"
                    | "ceiling"
                    | "round"
                    | "string-length"
            ) || args.iter().any(expr_is_position_sensitive)
        }
        Expr::Binary(op, lhs, rhs) => {
            matches!(
                op,
                BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Mod
            ) || expr_is_position_sensitive(lhs)
                || expr_is_position_sensitive(rhs)
        }
        Expr::Union(lhs, rhs) => expr_is_position_sensitive(lhs) || expr_is_position_sensitive(rhs),
        Expr::Filter {
            primary,
            predicates,
            trailing,
        } => {
            expr_is_position_sensitive(primary)
                || predicates.iter().any(expr_is_position_sensitive)
                || trailing
                    .iter()
                    .any(|s| s.predicates.iter().any(expr_is_position_sensitive))
        }
        Expr::LocationPath { steps, .. } => steps
            .iter()
            .any(|s| s.predicates.iter().any(expr_is_position_sensitive)),
        Expr::Literal(_) => false,
    }
}

fn push_double_slash_step(steps: &mut Vec<Step>, mut next: Step) {
    // Fuse `//child::test[preds]` into `descendant::test[preds]` when predicates do not depend on
    // sibling position, avoiding allocating all nodes in the document.
    if next.axis == Axis::Child && !next.predicates.iter().any(expr_is_position_sensitive) {
        next.axis = Axis::Descendant;
        steps.push(next);
    } else {
        let test = if matches!(next.axis, Axis::Child | Axis::Attribute) {
            NodeTest::Container
        } else {
            NodeTest::Node
        };
        steps.push(Step {
            axis: Axis::DescendantOrSelf,
            test,
            predicates: Vec::new(),
        });
        steps.push(next);
    }
}

fn push_double_slash_steps(steps: &mut Vec<Step>, mut tail: Vec<Step>) {
    if !tail.is_empty() {
        let first = tail.remove(0);
        push_double_slash_step(steps, first);
        steps.extend(tail);
    }
}

pub fn compile(expression: &str) -> Result<CompiledXPath, BadXPath> {
    let rewritten = to_document_context(expression);
    let tokens = tokenize(&rewritten).map_err(|msg| BadXPath::new(expression, msg))?;
    if tokens.is_empty() {
        return Err(BadXPath::new(expression, "empty XPath expression"));
    }
    let mut parser = Parser { tokens, pos: 0 };
    let expr = parser
        .parse_expr()
        .map_err(|msg| BadXPath::new(expression, msg))?;
    if parser.pos < parser.tokens.len() {
        return Err(BadXPath::new(
            expression,
            format!("unexpected token {:?}", parser.tokens[parser.pos]),
        ));
    }
    Ok(CompiledXPath(expr))
}

pub fn evaluate(
    doc: &Document,
    expr: &CompiledXPath,
    raw_expression: &str,
) -> Result<Vec<XPathItem>, BadXPath> {
    let root = XPathItem::Node(doc.document_node());
    let val =
        eval_expr(doc, &expr.0, &root, 1, 1).map_err(|msg| BadXPath::new(raw_expression, msg))?;
    match val {
        XPathValue::NodeSet(nodes) => Ok(nodes),
        other => {
            if to_boolean(doc, &other) {
                Ok(vec![XPathItem::Scalar])
            } else {
                Ok(Vec::new())
            }
        }
    }
}

fn eval_expr(
    doc: &Document,
    expr: &Expr,
    ctx_node: &XPathItem,
    ctx_pos: usize,
    ctx_size: usize,
) -> Result<XPathValue, String> {
    match expr {
        Expr::Number(n) => Ok(XPathValue::Number(*n)),
        Expr::Literal(s) => Ok(XPathValue::String(s.clone())),
        Expr::Neg(inner) => {
            let val = eval_expr(doc, inner, ctx_node, ctx_pos, ctx_size)?;
            Ok(XPathValue::Number(-to_number(doc, &val)))
        }
        Expr::LocationPath { absolute, steps } => {
            let start = if *absolute {
                vec![XPathItem::Node(doc.document_node())]
            } else {
                vec![ctx_node.clone()]
            };
            let result = eval_steps(doc, start, steps)?;
            Ok(XPathValue::NodeSet(result))
        }
        Expr::Filter {
            primary,
            predicates,
            trailing,
        } => {
            let val = eval_expr(doc, primary, ctx_node, ctx_pos, ctx_size)?;
            let mut nodes = match val {
                XPathValue::NodeSet(ns) => ns,
                _ => return Err("filter expression requires a node-set".to_string()),
            };
            for pred in predicates {
                nodes = filter_by_predicate(doc, nodes, pred)?;
            }
            if !trailing.is_empty() {
                nodes = eval_steps(doc, nodes, trailing)?;
            }
            Ok(XPathValue::NodeSet(nodes))
        }
        Expr::Union(lhs, rhs) => {
            let lval = eval_expr(doc, lhs, ctx_node, ctx_pos, ctx_size)?;
            let rval = eval_expr(doc, rhs, ctx_node, ctx_pos, ctx_size)?;
            let (mut lnodes, rnodes) = match (lval, rval) {
                (XPathValue::NodeSet(l), XPathValue::NodeSet(r)) => (l, r),
                _ => return Err("union operator '|' requires node-sets".to_string()),
            };
            lnodes.extend(rnodes);
            Ok(XPathValue::NodeSet(dedup_document_order(doc, lnodes)))
        }
        Expr::Binary(op, lhs, rhs) => eval_binary(doc, *op, lhs, rhs, ctx_node, ctx_pos, ctx_size),
        Expr::FunctionCall { name, args } => {
            eval_function(doc, name, args, ctx_node, ctx_pos, ctx_size)
        }
    }
}

fn eval_steps(
    doc: &Document,
    mut current: Vec<XPathItem>,
    steps: &[Step],
) -> Result<Vec<XPathItem>, String> {
    for step in steps {
        if current.is_empty() {
            break;
        }
        let multi_input = current.len() > 1;
        let mut next = Vec::new();
        for item in &current {
            let mut candidates = collect_axis(doc, item, step.axis, &step.test);
            if step.axis.is_reverse() {
                // Predicates on reverse axes use reverse document order for proximity position.
                for pred in &step.predicates {
                    candidates = filter_by_predicate(doc, candidates, pred)?;
                }
                candidates.reverse();
            } else {
                for pred in &step.predicates {
                    candidates = filter_by_predicate(doc, candidates, pred)?;
                }
            }
            next.extend(candidates);
        }
        if (multi_input || step.axis.is_reverse()) && next.len() > 1 {
            current = dedup_document_order(doc, next);
        } else {
            current = next;
        }
    }
    Ok(current)
}

fn match_simple_predicate(pred: &Expr) -> Option<(bool, &str, &str)> {
    let Expr::Binary(BinOp::Eq, lhs, rhs) = pred else {
        return None;
    };
    let (path, lit) = match (lhs.as_ref(), rhs.as_ref()) {
        (
            Expr::LocationPath {
                absolute: false,
                steps,
            },
            Expr::Literal(s),
        )
        | (
            Expr::Literal(s),
            Expr::LocationPath {
                absolute: false,
                steps,
            },
        ) if steps.len() == 1 && steps[0].predicates.is_empty() => (&steps[0], s.as_str()),
        _ => return None,
    };
    match (path.axis, &path.test) {
        (Axis::Attribute, NodeTest::Name(name)) => Some((true, name.as_str(), lit)),
        (Axis::Child, NodeTest::Name(name)) => Some((false, name.as_str(), lit)),
        _ => None,
    }
}

fn filter_by_predicate(
    doc: &Document,
    nodes: Vec<XPathItem>,
    pred: &Expr,
) -> Result<Vec<XPathItem>, String> {
    if let Some((is_attr, name, expected)) = match_simple_predicate(pred) {
        let mut kept = Vec::new();
        for item in nodes {
            let matched = match item {
                XPathItem::Node(id) if is_attr => doc.attr(id, name) == Some(expected),
                XPathItem::Node(id) => doc
                    .children(id)
                    .iter()
                    .any(|&cid| doc.tag(cid) == Some(name) && doc.text_equals(cid, expected)),
                _ => false,
            };
            if matched {
                kept.push(item);
            }
        }
        return Ok(kept);
    }

    let size = nodes.len();
    let mut kept = Vec::new();
    for (idx, item) in nodes.into_iter().enumerate() {
        let pos = idx + 1;
        let val = eval_expr(doc, pred, &item, pos, size)?;
        let matches = match val {
            XPathValue::Number(n) => (pos as f64) == n,
            other => to_boolean(doc, &other),
        };
        if matches {
            kept.push(item);
        }
    }
    Ok(kept)
}

fn collect_axis(doc: &Document, ctx: &XPathItem, axis: Axis, test: &NodeTest) -> Vec<XPathItem> {
    let mut out = Vec::new();
    match axis {
        Axis::Current => {
            if matches_test(doc, ctx, test, false) {
                out.push(ctx.clone());
            }
        }
        Axis::Attribute => {
            if let XPathItem::Node(id) = ctx {
                for (name, value) in doc.attrs(*id) {
                    let attr_item = XPathItem::Attr {
                        owner: *id,
                        name: name.clone(),
                        value: value.clone(),
                    };
                    if matches_test(doc, &attr_item, test, true) {
                        out.push(attr_item);
                    }
                }
            }
        }
        Axis::Namespace => {}
        Axis::Parent => {
            let parent = match ctx {
                XPathItem::Node(id) => doc.parent(*id),
                XPathItem::Attr { owner, .. } => Some(*owner),
                XPathItem::Scalar => None,
            };
            if let Some(pid) = parent {
                let item = XPathItem::Node(pid);
                if matches_test(doc, &item, test, false) {
                    out.push(item);
                }
            }
        }
        Axis::Child => {
            if let XPathItem::Node(id) = ctx {
                for &cid in doc.children(*id) {
                    let item = XPathItem::Node(cid);
                    if matches_test(doc, &item, test, false) {
                        out.push(item);
                    }
                }
            }
        }
        Axis::Descendant => {
            if let XPathItem::Node(id) = ctx {
                collect_descendants(doc, *id, test, false, &mut out);
            }
        }
        Axis::DescendantOrSelf => {
            if matches_test(doc, ctx, test, false) {
                out.push(ctx.clone());
            }
            if let XPathItem::Node(id) = ctx {
                collect_descendants(doc, *id, test, false, &mut out);
            }
        }
        Axis::Ancestor => {
            let mut cur = match ctx {
                XPathItem::Node(id) => doc.parent(*id),
                XPathItem::Attr { owner, .. } => Some(*owner),
                XPathItem::Scalar => None,
            };
            while let Some(pid) = cur {
                let item = XPathItem::Node(pid);
                if matches_test(doc, &item, test, false) {
                    out.push(item);
                }
                cur = doc.parent(pid);
            }
        }
        Axis::AncestorOrSelf => {
            if matches_test(doc, ctx, test, false) {
                out.push(ctx.clone());
            }
            let mut cur = match ctx {
                XPathItem::Node(id) => doc.parent(*id),
                XPathItem::Attr { owner, .. } => Some(*owner),
                XPathItem::Scalar => None,
            };
            while let Some(pid) = cur {
                let item = XPathItem::Node(pid);
                if matches_test(doc, &item, test, false) {
                    out.push(item);
                }
                cur = doc.parent(pid);
            }
        }
        Axis::FollowingSibling => {
            if let XPathItem::Node(id) = ctx {
                if let Some(pid) = doc.parent(*id) {
                    let siblings = doc.children(pid);
                    if let Some(pos) = siblings.iter().position(|&s| s == *id) {
                        for &sib in &siblings[pos + 1..] {
                            let item = XPathItem::Node(sib);
                            if matches_test(doc, &item, test, false) {
                                out.push(item);
                            }
                        }
                    }
                }
            }
        }
        Axis::PrecedingSibling => {
            if let XPathItem::Node(id) = ctx {
                if let Some(pid) = doc.parent(*id) {
                    let siblings = doc.children(pid);
                    if let Some(pos) = siblings.iter().position(|&s| s == *id) {
                        for &sib in siblings[..pos].iter().rev() {
                            let item = XPathItem::Node(sib);
                            if matches_test(doc, &item, test, false) {
                                out.push(item);
                            }
                        }
                    }
                }
            }
        }
        Axis::Following => {
            let start = match ctx {
                XPathItem::Node(id) => Some(*id),
                XPathItem::Attr { owner, .. } => Some(*owner),
                XPathItem::Scalar => None,
            };
            if let Some(mut cur) = start {
                while let Some(pid) = doc.parent(cur) {
                    let siblings = doc.children(pid);
                    if let Some(pos) = siblings.iter().position(|&s| s == cur) {
                        for &sib in &siblings[pos + 1..] {
                            let item = XPathItem::Node(sib);
                            if matches_test(doc, &item, test, false) {
                                out.push(item);
                            }
                            collect_descendants(doc, sib, test, false, &mut out);
                        }
                    }
                    cur = pid;
                }
            }
        }
        Axis::Preceding => {
            let start = match ctx {
                XPathItem::Node(id) => Some(*id),
                XPathItem::Attr { owner, .. } => Some(*owner),
                XPathItem::Scalar => None,
            };
            if let Some(mut cur) = start {
                while let Some(pid) = doc.parent(cur) {
                    let siblings = doc.children(pid);
                    if let Some(pos) = siblings.iter().position(|&s| s == cur) {
                        for &sib in siblings[..pos].iter().rev() {
                            collect_descendants(doc, sib, test, true, &mut out);
                            let item = XPathItem::Node(sib);
                            if matches_test(doc, &item, test, false) {
                                out.push(item);
                            }
                        }
                    }
                    cur = pid;
                }
            }
        }
    }
    out
}

fn collect_descendants(
    doc: &Document,
    id: NodeId,
    test: &NodeTest,
    reverse: bool,
    out: &mut Vec<XPathItem>,
) {
    let children = doc.children(id);
    if reverse {
        for &cid in children.iter().rev() {
            collect_descendants(doc, cid, test, true, out);
            let item = XPathItem::Node(cid);
            if matches_test(doc, &item, test, false) {
                out.push(item);
            }
        }
    } else {
        for &cid in children {
            let item = XPathItem::Node(cid);
            if matches_test(doc, &item, test, false) {
                out.push(item);
            }
            collect_descendants(doc, cid, test, false, out);
        }
    }
}

fn matches_test(doc: &Document, item: &XPathItem, test: &NodeTest, attr_axis: bool) -> bool {
    match test {
        NodeTest::Node => true,
        NodeTest::Container => matches!(
            item,
            XPathItem::Node(id)
                if matches!(doc.node(*id).kind, NodeKind::Document | NodeKind::Element { .. })
        ),
        NodeTest::Text => {
            matches!(item, XPathItem::Node(id) if matches!(doc.node(*id).kind, NodeKind::Text(_)))
        }
        NodeTest::Comment => {
            matches!(item, XPathItem::Node(id) if matches!(doc.node(*id).kind, NodeKind::Comment(_)))
        }
        NodeTest::ProcessingInstruction(expected) => match item {
            XPathItem::Node(id) => match &doc.node(*id).kind {
                NodeKind::ProcessingInstruction { target, .. } => {
                    expected.as_ref().is_none_or(|exp| exp == target)
                }
                _ => false,
            },
            _ => false,
        },
        NodeTest::Any => {
            if attr_axis {
                matches!(item, XPathItem::Attr { .. })
            } else {
                matches!(item, XPathItem::Node(id) if doc.is_element(*id))
            }
        }
        NodeTest::Name(wanted) => match item {
            XPathItem::Attr { name, .. } if attr_axis => name == wanted,
            XPathItem::Node(id) if !attr_axis => doc.tag(*id) == Some(wanted.as_str()),
            _ => false,
        },
        NodeTest::PrefixWildcard(prefix) => {
            let prefix_colon = format!("{prefix}:");
            match item {
                XPathItem::Attr { name, .. } if attr_axis => name.starts_with(&prefix_colon),
                XPathItem::Node(id) if !attr_axis => doc
                    .tag(*id)
                    .is_some_and(|tag| tag.starts_with(&prefix_colon)),
                _ => false,
            }
        }
    }
}

fn dedup_document_order(doc: &Document, items: Vec<XPathItem>) -> Vec<XPathItem> {
    if items.len() <= 1 {
        return items;
    }
    let mut seen: HashSet<XPathItem> = HashSet::with_capacity(items.len());
    let mut unique: Vec<XPathItem> = Vec::with_capacity(items.len());
    for item in items {
        if seen.insert(item.clone()) {
            unique.push(item);
        }
    }
    unique.sort_by(|a, b| compare_items(doc, a, b));
    unique
}

fn compare_items(doc: &Document, a: &XPathItem, b: &XPathItem) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    match (a, b) {
        (XPathItem::Node(na), XPathItem::Node(nb)) => doc.compare_document_order(*na, *nb),
        (
            XPathItem::Attr {
                owner: oa,
                name: na,
                ..
            },
            XPathItem::Attr {
                owner: ob,
                name: nb,
                ..
            },
        ) => doc.compare_document_order(*oa, *ob).then_with(|| {
            let pa = doc
                .attrs(*oa)
                .iter()
                .position(|(k, _)| k == na)
                .unwrap_or(usize::MAX);
            let pb = doc
                .attrs(*ob)
                .iter()
                .position(|(k, _)| k == nb)
                .unwrap_or(usize::MAX);
            pa.cmp(&pb)
        }),
        (XPathItem::Node(na), XPathItem::Attr { owner: ob, .. }) => {
            doc.compare_document_order(*na, *ob).then(Ordering::Less)
        }
        (XPathItem::Attr { owner: oa, .. }, XPathItem::Node(nb)) => {
            doc.compare_document_order(*oa, *nb).then(Ordering::Greater)
        }
        (XPathItem::Scalar, XPathItem::Scalar) => Ordering::Equal,
        (XPathItem::Scalar, _) => Ordering::Greater,
        (_, XPathItem::Scalar) => Ordering::Less,
    }
}

fn eval_binary(
    doc: &Document,
    op: BinOp,
    lhs: &Expr,
    rhs: &Expr,
    ctx_node: &XPathItem,
    ctx_pos: usize,
    ctx_size: usize,
) -> Result<XPathValue, String> {
    match op {
        BinOp::Or => {
            let lv = eval_expr(doc, lhs, ctx_node, ctx_pos, ctx_size)?;
            if to_boolean(doc, &lv) {
                return Ok(XPathValue::Bool(true));
            }
            let rv = eval_expr(doc, rhs, ctx_node, ctx_pos, ctx_size)?;
            Ok(XPathValue::Bool(to_boolean(doc, &rv)))
        }
        BinOp::And => {
            let lv = eval_expr(doc, lhs, ctx_node, ctx_pos, ctx_size)?;
            if !to_boolean(doc, &lv) {
                return Ok(XPathValue::Bool(false));
            }
            let rv = eval_expr(doc, rhs, ctx_node, ctx_pos, ctx_size)?;
            Ok(XPathValue::Bool(to_boolean(doc, &rv)))
        }
        BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
            let lv = eval_expr(doc, lhs, ctx_node, ctx_pos, ctx_size)?;
            let rv = eval_expr(doc, rhs, ctx_node, ctx_pos, ctx_size)?;
            Ok(XPathValue::Bool(compare_values(doc, op, &lv, &rv)))
        }
        BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Mod => {
            let lv = to_number(doc, &eval_expr(doc, lhs, ctx_node, ctx_pos, ctx_size)?);
            let rv = to_number(doc, &eval_expr(doc, rhs, ctx_node, ctx_pos, ctx_size)?);
            let result = match op {
                BinOp::Add => lv + rv,
                BinOp::Sub => lv - rv,
                BinOp::Mul => lv * rv,
                BinOp::Div => lv / rv,
                BinOp::Mod => lv % rv,
                _ => unreachable!(),
            };
            Ok(XPathValue::Number(result))
        }
    }
}

fn compare_values(doc: &Document, op: BinOp, lv: &XPathValue, rv: &XPathValue) -> bool {
    let is_eq = matches!(op, BinOp::Eq | BinOp::Ne);
    match (lv, rv) {
        (XPathValue::NodeSet(lns), XPathValue::NodeSet(rns)) => {
            let rvals: Vec<String> = rns.iter().map(|n| item_string_value(doc, n)).collect();
            for ln in lns {
                let ls = item_string_value(doc, ln);
                for rs in &rvals {
                    if is_eq {
                        if compare_str(op, &ls, rs) {
                            return true;
                        }
                    } else if compare_num(op, str_to_number(&ls), str_to_number(rs)) {
                        return true;
                    }
                }
            }
            false
        }
        (XPathValue::NodeSet(ns), other) => compare_nodeset_scalar(doc, op, ns, other, false),
        (other, XPathValue::NodeSet(ns)) => compare_nodeset_scalar(doc, op, ns, other, true),
        _ => {
            if is_eq {
                if matches!(lv, XPathValue::Bool(_)) || matches!(rv, XPathValue::Bool(_)) {
                    let lb = to_boolean(doc, lv);
                    let rb = to_boolean(doc, rv);
                    return match op {
                        BinOp::Eq => lb == rb,
                        BinOp::Ne => lb != rb,
                        _ => unreachable!(),
                    };
                }
                if matches!(lv, XPathValue::Number(_)) || matches!(rv, XPathValue::Number(_)) {
                    return compare_num(op, to_number(doc, lv), to_number(doc, rv));
                }
                compare_str(op, &to_string(doc, lv), &to_string(doc, rv))
            } else {
                compare_num(op, to_number(doc, lv), to_number(doc, rv))
            }
        }
    }
}

fn compare_nodeset_scalar(
    doc: &Document,
    op: BinOp,
    ns: &[XPathItem],
    scalar: &XPathValue,
    reversed: bool,
) -> bool {
    let eff_op = if reversed { flip_op(op) } else { op };
    match scalar {
        XPathValue::Bool(b) => {
            let ns_bool = !ns.is_empty();
            match eff_op {
                BinOp::Eq => ns_bool == *b,
                BinOp::Ne => ns_bool != *b,
                _ => compare_num(eff_op, bool_to_number(ns_bool), bool_to_number(*b)),
            }
        }
        XPathValue::Number(rn) => ns
            .iter()
            .any(|item| compare_num(eff_op, str_to_number(&item_string_value(doc, item)), *rn)),
        XPathValue::String(rs) => ns.iter().any(|item| {
            let ls = item_string_value(doc, item);
            if matches!(eff_op, BinOp::Eq | BinOp::Ne) {
                compare_str(eff_op, &ls, rs)
            } else {
                compare_num(eff_op, str_to_number(&ls), str_to_number(rs))
            }
        }),
        XPathValue::NodeSet(_) => unreachable!(),
    }
}

fn flip_op(op: BinOp) -> BinOp {
    match op {
        BinOp::Lt => BinOp::Gt,
        BinOp::Le => BinOp::Ge,
        BinOp::Gt => BinOp::Lt,
        BinOp::Ge => BinOp::Le,
        other => other,
    }
}

fn compare_str(op: BinOp, a: &str, b: &str) -> bool {
    match op {
        BinOp::Eq => a == b,
        BinOp::Ne => a != b,
        _ => unreachable!(),
    }
}

fn compare_num(op: BinOp, a: f64, b: f64) -> bool {
    match op {
        BinOp::Eq => a == b,
        BinOp::Ne => a != b,
        BinOp::Lt => a < b,
        BinOp::Le => a <= b,
        BinOp::Gt => a > b,
        BinOp::Ge => a >= b,
        _ => unreachable!(),
    }
}

fn item_string_value(doc: &Document, item: &XPathItem) -> String {
    match item {
        XPathItem::Attr { value, .. } => value.clone(),
        XPathItem::Node(id) => match &doc.node(*id).kind {
            NodeKind::Text(s) | NodeKind::Comment(s) => s.clone(),
            NodeKind::ProcessingInstruction { content, .. } => content.clone().unwrap_or_default(),
            NodeKind::Document | NodeKind::Element { .. } => doc.iter_text(*id),
        },
        XPathItem::Scalar => String::new(),
    }
}

fn item_name(doc: &Document, item: &XPathItem) -> String {
    match item {
        XPathItem::Attr { name, .. } => name.clone(),
        XPathItem::Node(id) => match &doc.node(*id).kind {
            NodeKind::Element { tag, .. } => tag.clone(),
            NodeKind::ProcessingInstruction { target, .. } => target.clone(),
            _ => String::new(),
        },
        XPathItem::Scalar => String::new(),
    }
}

fn to_string(doc: &Document, val: &XPathValue) -> String {
    match val {
        XPathValue::String(s) => s.clone(),
        XPathValue::Bool(b) => if *b { "true" } else { "false" }.to_string(),
        XPathValue::Number(n) => format_xpath_number(*n),
        XPathValue::NodeSet(ns) => ns
            .first()
            .map(|first| item_string_value(doc, first))
            .unwrap_or_default(),
    }
}

fn format_xpath_number(n: f64) -> String {
    if n.is_nan() {
        return "NaN".to_string();
    }
    if n == 0.0 {
        return "0".to_string();
    }
    if n.is_infinite() {
        return if n.is_sign_positive() {
            "Infinity"
        } else {
            "-Infinity"
        }
        .to_string();
    }
    if n.fract() == 0.0 && n.abs() < 1e16 {
        format!("{:.0}", n)
    } else {
        format!("{n}")
    }
}

fn to_boolean(_doc: &Document, val: &XPathValue) -> bool {
    match val {
        XPathValue::Bool(b) => *b,
        XPathValue::Number(n) => *n != 0.0 && !n.is_nan(),
        XPathValue::String(s) => !s.is_empty(),
        XPathValue::NodeSet(ns) => !ns.is_empty(),
    }
}

fn bool_to_number(b: bool) -> f64 {
    if b {
        1.0
    } else {
        0.0
    }
}

fn str_to_number(s: &str) -> f64 {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return f64::NAN;
    }
    trimmed.parse::<f64>().unwrap_or(f64::NAN)
}

fn to_number(doc: &Document, val: &XPathValue) -> f64 {
    match val {
        XPathValue::Number(n) => *n,
        XPathValue::Bool(b) => bool_to_number(*b),
        XPathValue::String(s) => str_to_number(s),
        XPathValue::NodeSet(_) => str_to_number(&to_string(doc, val)),
    }
}

fn eval_function(
    doc: &Document,
    name: &str,
    args: &[Expr],
    ctx_node: &XPathItem,
    ctx_pos: usize,
    ctx_size: usize,
) -> Result<XPathValue, String> {
    let eval_arg = |idx: usize| eval_expr(doc, &args[idx], ctx_node, ctx_pos, ctx_size);
    let check_arity = |min: usize, max: usize| -> Result<(), String> {
        if args.len() < min || args.len() > max {
            Err(format!(
                "function '{name}' expected {min}..={max} args, got {}",
                args.len()
            ))
        } else {
            Ok(())
        }
    };

    match name {
        "last" => {
            check_arity(0, 0)?;
            Ok(XPathValue::Number(ctx_size as f64))
        }
        "position" => {
            check_arity(0, 0)?;
            Ok(XPathValue::Number(ctx_pos as f64))
        }
        "count" => {
            check_arity(1, 1)?;
            match eval_arg(0)? {
                XPathValue::NodeSet(ns) => Ok(XPathValue::Number(ns.len() as f64)),
                _ => Err("count() requires a node-set argument".to_string()),
            }
        }
        "name" | "local-name" => {
            check_arity(0, 1)?;
            let full = if args.is_empty() {
                item_name(doc, ctx_node)
            } else {
                match eval_arg(0)? {
                    XPathValue::NodeSet(ns) => {
                        ns.first().map(|n| item_name(doc, n)).unwrap_or_default()
                    }
                    _ => return Err(format!("{name}() requires a node-set argument")),
                }
            };
            if name == "local-name" {
                let local = full.split(':').next_back().unwrap_or(&full).to_string();
                Ok(XPathValue::String(local))
            } else {
                Ok(XPathValue::String(full))
            }
        }
        "namespace-uri" => {
            check_arity(0, 1)?;
            if args.len() == 1 && !matches!(eval_arg(0)?, XPathValue::NodeSet(_)) {
                return Err("namespace-uri() requires a node-set argument".to_string());
            }
            Ok(XPathValue::String(String::new()))
        }
        "string" => {
            check_arity(0, 1)?;
            if args.is_empty() {
                Ok(XPathValue::String(item_string_value(doc, ctx_node)))
            } else {
                let v = eval_arg(0)?;
                Ok(XPathValue::String(to_string(doc, &v)))
            }
        }
        "concat" => {
            if args.len() < 2 {
                return Err("concat() requires at least 2 arguments".to_string());
            }
            let mut out = String::new();
            for i in 0..args.len() {
                let v = eval_arg(i)?;
                out.push_str(&to_string(doc, &v));
            }
            Ok(XPathValue::String(out))
        }
        "starts-with" => {
            check_arity(2, 2)?;
            let a = to_string(doc, &eval_arg(0)?);
            let b = to_string(doc, &eval_arg(1)?);
            Ok(XPathValue::Bool(a.starts_with(&b)))
        }
        "contains" => {
            check_arity(2, 2)?;
            let a = to_string(doc, &eval_arg(0)?);
            let b = to_string(doc, &eval_arg(1)?);
            Ok(XPathValue::Bool(a.contains(&b)))
        }
        "substring-before" => {
            check_arity(2, 2)?;
            let a = to_string(doc, &eval_arg(0)?);
            let b = to_string(doc, &eval_arg(1)?);
            let out = match a.find(&b) {
                Some(idx) => a[..idx].to_string(),
                None => String::new(),
            };
            Ok(XPathValue::String(out))
        }
        "substring-after" => {
            check_arity(2, 2)?;
            let a = to_string(doc, &eval_arg(0)?);
            let b = to_string(doc, &eval_arg(1)?);
            let out = match a.find(&b) {
                Some(idx) => a[idx + b.len()..].to_string(),
                None => String::new(),
            };
            Ok(XPathValue::String(out))
        }
        "substring" => {
            check_arity(2, 3)?;
            let s = to_string(doc, &eval_arg(0)?);
            let start = xpath_round(to_number(doc, &eval_arg(1)?));
            let len = if args.len() == 3 {
                Some(xpath_round(to_number(doc, &eval_arg(2)?)))
            } else {
                None
            };
            let chars: Vec<char> = s.chars().collect();
            let mut out = String::new();
            for (idx, &ch) in chars.iter().enumerate() {
                let pos = (idx + 1) as f64;
                let after_start = pos >= start;
                let before_end = match len {
                    Some(l) => pos < start + l,
                    None => true,
                };
                if after_start && before_end {
                    out.push(ch);
                }
            }
            Ok(XPathValue::String(out))
        }
        "string-length" => {
            check_arity(0, 1)?;
            let s = if args.is_empty() {
                item_string_value(doc, ctx_node)
            } else {
                to_string(doc, &eval_arg(0)?)
            };
            Ok(XPathValue::Number(s.chars().count() as f64))
        }
        "normalize-space" => {
            check_arity(0, 1)?;
            let s = if args.is_empty() {
                item_string_value(doc, ctx_node)
            } else {
                to_string(doc, &eval_arg(0)?)
            };
            let normalized = s.split_whitespace().collect::<Vec<_>>().join(" ");
            Ok(XPathValue::String(normalized))
        }
        "translate" => {
            check_arity(3, 3)?;
            let src = to_string(doc, &eval_arg(0)?);
            let from: Vec<char> = to_string(doc, &eval_arg(1)?).chars().collect();
            let to: Vec<char> = to_string(doc, &eval_arg(2)?).chars().collect();
            let mut out = String::with_capacity(src.len());
            for ch in src.chars() {
                if let Some(pos) = from.iter().position(|&c| c == ch) {
                    if let Some(&rep) = to.get(pos) {
                        out.push(rep);
                    }
                } else {
                    out.push(ch);
                }
            }
            Ok(XPathValue::String(out))
        }
        "boolean" => {
            check_arity(1, 1)?;
            let v = eval_arg(0)?;
            Ok(XPathValue::Bool(to_boolean(doc, &v)))
        }
        "not" => {
            check_arity(1, 1)?;
            let v = eval_arg(0)?;
            Ok(XPathValue::Bool(!to_boolean(doc, &v)))
        }
        "true" => {
            check_arity(0, 0)?;
            Ok(XPathValue::Bool(true))
        }
        "false" => {
            check_arity(0, 0)?;
            Ok(XPathValue::Bool(false))
        }
        "lang" => {
            check_arity(1, 1)?;
            let wanted = to_string(doc, &eval_arg(0)?).to_ascii_lowercase();
            let mut cur = match ctx_node {
                XPathItem::Node(id) => Some(*id),
                XPathItem::Attr { owner, .. } => Some(*owner),
                XPathItem::Scalar => None,
            };
            while let Some(id) = cur {
                if let Some(lang) = doc.attr(id, "xml:lang") {
                    let lower = lang.to_ascii_lowercase();
                    let matched = lower == wanted || lower.starts_with(&format!("{wanted}-"));
                    return Ok(XPathValue::Bool(matched));
                }
                cur = doc.parent(id);
            }
            Ok(XPathValue::Bool(false))
        }
        "number" => {
            check_arity(0, 1)?;
            if args.is_empty() {
                Ok(XPathValue::Number(str_to_number(&item_string_value(
                    doc, ctx_node,
                ))))
            } else {
                let v = eval_arg(0)?;
                Ok(XPathValue::Number(to_number(doc, &v)))
            }
        }
        "sum" => {
            check_arity(1, 1)?;
            match eval_arg(0)? {
                XPathValue::NodeSet(ns) => {
                    let mut total = 0.0;
                    for item in &ns {
                        total += str_to_number(&item_string_value(doc, item));
                    }
                    Ok(XPathValue::Number(total))
                }
                _ => Err("sum() requires a node-set argument".to_string()),
            }
        }
        "floor" => {
            check_arity(1, 1)?;
            Ok(XPathValue::Number(to_number(doc, &eval_arg(0)?).floor()))
        }
        "ceiling" => {
            check_arity(1, 1)?;
            Ok(XPathValue::Number(to_number(doc, &eval_arg(0)?).ceil()))
        }
        "round" => {
            check_arity(1, 1)?;
            Ok(XPathValue::Number(xpath_round(to_number(
                doc,
                &eval_arg(0)?,
            ))))
        }
        "id" => {
            check_arity(1, 1)?;
            let _ = eval_arg(0)?;
            Ok(XPathValue::NodeSet(Vec::new()))
        }
        _ => Err(format!("unknown XPath function '{name}'")),
    }
}

fn xpath_round(x: f64) -> f64 {
    if x.is_nan() || x.is_infinite() || x == 0.0 {
        return x;
    }
    if (-0.5..0.0).contains(&x) {
        return -0.0;
    }
    (x + 0.5).floor()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn document_context_rewriting() {
        let cases = [
            (
                r#"Defs/StatDef[defName="X"]"#,
                r#"/Defs/StatDef[defName="X"]"#,
            ),
            ("/Defs/ThingDef", "/Defs/ThingDef"),
            ("*/ThingDef", "/*/ThingDef"),
            ("//ThingDef", "//ThingDef"),
            (".//li[@Class='X']", "//li[@Class='X']"),
            ("./Defs", "/Defs"),
            (".", "/"),
            ("Defs/A | Defs/B", "/Defs/A | /Defs/B"),
            (r#"Defs/A[x="a|b"]"#, r#"/Defs/A[x="a|b"]"#),
        ];
        for (expr, expected) in cases {
            assert_eq!(to_document_context(expr), expected);
        }
    }

    #[test]
    fn union_split_respects_quotes_and_brackets() {
        assert_eq!(split_union(r#"a[b="x|y"]|c"#), vec![r#"a[b="x|y"]"#, "c"]);
    }

    #[test]
    fn evaluates_common_rimworld_xpaths() {
        let xml = r#"<Defs>
          <ThingDef Name="BaseGun">
            <defName>Gun_AssaultRifle</defName>
            <statBases><Mass>3.5</Mass><Bulk>10</Bulk></statBases>
            <weaponTags><li>IndustrialGunAdvanced</li><li>CE_AI_AR</li></weaponTags>
          </ThingDef>
          <ThingDef>
            <defName>Gun_Autopistol</defName>
            <statBases><Mass>1.2</Mass></statBases>
          </ThingDef>
        </Defs>"#;
        let doc = Document::parse_str(xml).unwrap();
        let e1 = compile(
            r#"Defs/ThingDef[defName="Gun_AssaultRifle"]/statBases[Mass="3.5" and Bulk="10"]"#,
        )
        .unwrap();
        assert_eq!(evaluate(&doc, &e1, "").unwrap().len(), 1);

        let e2 = compile(r#"Defs/ThingDef[weaponTags/li[contains(text(), "CE_AI")]]"#).unwrap();
        assert_eq!(evaluate(&doc, &e2, "").unwrap().len(), 1);

        let e3 =
            compile(r#"Defs/ThingDef[@Name="BaseGun"] | Defs/ThingDef[defName="Gun_Autopistol"]"#)
                .unwrap();
        assert_eq!(evaluate(&doc, &e3, "").unwrap().len(), 2);

        let e4 = compile(r#"Defs/ThingDef[statBases/Mass > 2]"#).unwrap();
        assert_eq!(evaluate(&doc, &e4, "").unwrap().len(), 1);

        let e5 = compile(r#"Defs/ThingDef[not(@Name)]"#).unwrap();
        assert_eq!(evaluate(&doc, &e5, "").unwrap().len(), 1);
    }

    #[test]
    fn evaluates_xpath_edge_cases_and_document_order() {
        let xml = r#"<Defs>
          <Group>
            <li id="a1">First</li>
            <li id="a2">Second</li>
            <mod>CustomTag</mod>
          </Group>
          <Group>
            <li id="b1">Third</li>
            <li id="b2">Fourth</li>
          </Group>
        </Defs>"#;
        let doc = Document::parse_str(xml).unwrap();

        // //li[1] picks the 1st li under EACH parent, whereas (//li)[1] picks the 1st li globally.
        let per_parent = compile("//li[1]").unwrap();
        assert_eq!(evaluate(&doc, &per_parent, "").unwrap().len(), 2);
        let global_first = compile("(//li)[1]").unwrap();
        let gf_items = evaluate(&doc, &global_first, "").unwrap();
        assert_eq!(gf_items.len(), 1);
        assert_eq!(
            doc.attr(gf_items[0].as_element(&doc).unwrap(), "id"),
            Some("a1")
        );

        // Reverse axis proximity position: preceding-sibling::li[1] is the immediately preceding li.
        let prec = compile(r#"//li[@id="a2"]/preceding-sibling::li[1]"#).unwrap();
        let prec_items = evaluate(&doc, &prec, "").unwrap();
        assert_eq!(prec_items.len(), 1);
        assert_eq!(
            doc.attr(prec_items[0].as_element(&doc).unwrap(), "id"),
            Some("a1")
        );

        // Union always returns document order even when written right-to-left.
        let union = compile(r#"//li[@id="b2"] | //li[@id="a1"]"#).unwrap();
        let u_items = evaluate(&doc, &union, "").unwrap();
        assert_eq!(u_items.len(), 2);
        assert_eq!(
            doc.attr(u_items[0].as_element(&doc).unwrap(), "id"),
            Some("a1")
        );
        assert_eq!(
            doc.attr(u_items[1].as_element(&doc).unwrap(), "id"),
            Some("b2")
        );

        // Element named `mod` vs arithmetic `mod` operator disambiguation.
        let mod_el = compile(r#"Defs/Group[mod="CustomTag" and count(li) mod 2 = 0]"#).unwrap();
        assert_eq!(evaluate(&doc, &mod_el, "").unwrap().len(), 1);

        // Empty nodeset compared with != must be false per XPath 1.0 section 3.4.
        let empty_ne = compile(r#"Defs/Group[missing != "x"]"#).unwrap();
        assert_eq!(evaluate(&doc, &empty_ne, "").unwrap().len(), 0);

        // Core string functions.
        let str_fn =
            compile(r#"//li[starts-with(normalize-space(.), "Sec") and string-length(.) = 6]"#)
                .unwrap();
        assert_eq!(evaluate(&doc, &str_fn, "").unwrap().len(), 1);
    }
}
