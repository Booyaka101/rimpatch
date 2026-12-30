use std::collections::HashSet;
use std::fmt;

use xmlparser::{ElementEnd, Token, Tokenizer};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct NodeId(pub usize);

#[derive(Debug, Clone)]
pub enum NodeKind {
    Document,
    Element {
        tag: String,
        attrs: Vec<(String, String)>,
    },
    Text(String),
    Comment(String),
    ProcessingInstruction {
        target: String,
        content: Option<String>,
    },
}

#[derive(Debug, Clone)]
pub struct Node {
    pub parent: Option<NodeId>,
    pub children: Vec<NodeId>,
    pub line: usize,
    pub kind: NodeKind,
}

#[derive(Debug, Clone)]
pub struct XmlSyntaxError {
    pub line: usize,
    pub message: String,
}

impl fmt::Display for XmlSyntaxError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.message)
    }
}

impl std::error::Error for XmlSyntaxError {}

#[derive(Debug, Clone)]
pub struct Document {
    nodes: Vec<Node>,
    root_doc: NodeId,
}

impl Document {
    pub fn new_empty() -> Self {
        let doc_node = Node {
            parent: None,
            children: Vec::new(),
            line: 1,
            kind: NodeKind::Document,
        };
        Self {
            nodes: vec![doc_node],
            root_doc: NodeId(0),
        }
    }

    pub fn new_with_root(tag: &str) -> (Self, NodeId) {
        let mut doc = Self::new_empty();
        let root = doc.create_element(tag, Vec::new(), 1);
        doc.append_child(doc.root_doc, root);
        (doc, root)
    }

    pub fn parse_bytes(bytes: &[u8]) -> Result<Self, XmlSyntaxError> {
        let stripped = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
        let text = std::str::from_utf8(stripped).map_err(|err| XmlSyntaxError {
            line: 1,
            message: format!("invalid UTF-8: {err}"),
        })?;
        Self::parse_str(text)
    }

    pub fn parse_str(input: &str) -> Result<Self, XmlSyntaxError> {
        let line_starts = build_line_starts(input);
        let mut doc = Self::new_empty();
        let mut stack: Vec<(NodeId, String, usize)> = Vec::new();
        struct PendingElement {
            id: NodeId,
            tag: String,
            attrs: Vec<(String, String)>,
            seen: HashSet<String>,
        }
        let mut current_el: Option<PendingElement> = None;
        let mut root_count = 0usize;

        for token_res in Tokenizer::from(input) {
            let token = token_res.map_err(|err| {
                let pos = err.pos();
                XmlSyntaxError {
                    line: pos.row as usize,
                    message: err.to_string(),
                }
            })?;

            match token {
                Token::Declaration { .. }
                | Token::DtdStart { .. }
                | Token::EmptyDtd { .. }
                | Token::EntityDeclaration { .. }
                | Token::DtdEnd { .. } => {}
                Token::Comment { text, span } => {
                    let line = line_for_offset(&line_starts, span.start());
                    let id = doc.alloc(Node {
                        parent: None,
                        children: Vec::new(),
                        line,
                        kind: NodeKind::Comment(text.as_str().to_string()),
                    });
                    let parent = stack.last().map(|(id, _, _)| *id).unwrap_or(doc.root_doc);
                    doc.append_child(parent, id);
                }
                Token::ProcessingInstruction {
                    target,
                    content,
                    span,
                } => {
                    let line = line_for_offset(&line_starts, span.start());
                    let id = doc.alloc(Node {
                        parent: None,
                        children: Vec::new(),
                        line,
                        kind: NodeKind::ProcessingInstruction {
                            target: target.as_str().to_string(),
                            content: content.map(|c| c.as_str().to_string()),
                        },
                    });
                    let parent = stack.last().map(|(id, _, _)| *id).unwrap_or(doc.root_doc);
                    doc.append_child(parent, id);
                }
                Token::ElementStart {
                    prefix,
                    local,
                    span,
                } => {
                    let tag = qualified_name(prefix.as_str(), local.as_str());
                    let line = line_for_offset(&line_starts, span.start());
                    if stack.is_empty() {
                        root_count += 1;
                        if root_count > 1 {
                            return Err(XmlSyntaxError {
                                line,
                                message: "Extra content at the end of the document".to_string(),
                            });
                        }
                    }
                    let id = doc.alloc(Node {
                        parent: None,
                        children: Vec::new(),
                        line,
                        kind: NodeKind::Element {
                            tag: tag.clone(),
                            attrs: Vec::new(),
                        },
                    });
                    current_el = Some(PendingElement {
                        id,
                        tag,
                        attrs: Vec::new(),
                        seen: HashSet::new(),
                    });
                }
                Token::Attribute {
                    prefix,
                    local,
                    value,
                    span,
                } => {
                    let name = qualified_name(prefix.as_str(), local.as_str());
                    let line = line_for_offset(&line_starts, span.start());
                    let unescaped = unescape_xml(value.as_str(), line)?;
                    if let Some(ref mut pending) = current_el {
                        if !pending.seen.insert(name.clone()) {
                            return Err(XmlSyntaxError {
                                line,
                                message: format!("Attribute {name} redefined"),
                            });
                        }
                        pending.attrs.push((name, unescaped));
                    }
                }
                Token::ElementEnd { end, span } => {
                    let line = line_for_offset(&line_starts, span.start());
                    match end {
                        ElementEnd::Open => {
                            if let Some(pending) = current_el.take() {
                                if let NodeKind::Element {
                                    attrs: ref mut a, ..
                                } = doc.nodes[pending.id.0].kind
                                {
                                    *a = pending.attrs;
                                }
                                let parent =
                                    stack.last().map(|(pid, _, _)| *pid).unwrap_or(doc.root_doc);
                                doc.append_child(parent, pending.id);
                                stack.push((pending.id, pending.tag, doc.nodes[pending.id.0].line));
                            }
                        }
                        ElementEnd::Empty => {
                            if let Some(pending) = current_el.take() {
                                if let NodeKind::Element {
                                    attrs: ref mut a, ..
                                } = doc.nodes[pending.id.0].kind
                                {
                                    *a = pending.attrs;
                                }
                                let parent =
                                    stack.last().map(|(pid, _, _)| *pid).unwrap_or(doc.root_doc);
                                doc.append_child(parent, pending.id);
                            }
                        }
                        ElementEnd::Close(prefix, local) => {
                            let closing = qualified_name(prefix.as_str(), local.as_str());
                            match stack.pop() {
                                Some((_, open_tag, open_line)) => {
                                    if open_tag != closing {
                                        return Err(XmlSyntaxError {
                                            line,
                                            message: format!(
                                                "Opening and ending tag mismatch: {open_tag} line {open_line} and {closing}"
                                            ),
                                        });
                                    }
                                }
                                None => {
                                    return Err(XmlSyntaxError {
                                        line,
                                        message: format!("Unexpected closing tag </{closing}>"),
                                    });
                                }
                            }
                        }
                    }
                }
                Token::Text { text } => {
                    let line = line_for_offset(&line_starts, text.start());
                    if stack.is_empty() {
                        if !text.as_str().trim().is_empty() {
                            return Err(XmlSyntaxError {
                                line,
                                message: "Extra content at the end of the document".to_string(),
                            });
                        }
                        continue;
                    }
                    let unescaped = unescape_xml(text.as_str(), line)?;
                    let parent = stack.last().expect("non-empty stack").0;
                    doc.append_text(parent, unescaped, line);
                }
                Token::Cdata { text, span } => {
                    let line = line_for_offset(&line_starts, span.start());
                    if let Some(&(parent, _, _)) = stack.last() {
                        doc.append_text(parent, text.as_str().to_string(), line);
                    }
                }
            }
        }

        if let Some((_, open_tag, open_line)) = stack.pop() {
            let eof_line = line_starts.len();
            return Err(XmlSyntaxError {
                line: eof_line,
                message: format!("Premature end of data in tag {open_tag} line {open_line}"),
            });
        }
        if root_count == 0 {
            return Err(XmlSyntaxError {
                line: 1,
                message: "Document is empty".to_string(),
            });
        }

        Ok(doc)
    }

    fn alloc(&mut self, node: Node) -> NodeId {
        let id = NodeId(self.nodes.len());
        self.nodes.push(node);
        id
    }

    pub fn document_node(&self) -> NodeId {
        self.root_doc
    }

    pub fn root_element(&self) -> Option<NodeId> {
        self.child_elements(self.root_doc).into_iter().next()
    }

    pub fn node(&self, id: NodeId) -> &Node {
        &self.nodes[id.0]
    }

    pub fn node_mut(&mut self, id: NodeId) -> &mut Node {
        &mut self.nodes[id.0]
    }

    pub fn parent(&self, id: NodeId) -> Option<NodeId> {
        self.nodes[id.0].parent
    }

    pub fn children(&self, id: NodeId) -> &[NodeId] {
        &self.nodes[id.0].children
    }

    pub fn line(&self, id: NodeId) -> usize {
        self.nodes[id.0].line
    }

    pub fn tag(&self, id: NodeId) -> Option<&str> {
        match &self.nodes[id.0].kind {
            NodeKind::Element { tag, .. } => Some(tag.as_str()),
            _ => None,
        }
    }

    pub fn set_tag(&mut self, id: NodeId, new_tag: String) {
        if let NodeKind::Element { tag, .. } = &mut self.nodes[id.0].kind {
            *tag = new_tag;
        }
    }

    pub fn is_element(&self, id: NodeId) -> bool {
        matches!(self.nodes[id.0].kind, NodeKind::Element { .. })
    }

    pub fn attrs(&self, id: NodeId) -> &[(String, String)] {
        match &self.nodes[id.0].kind {
            NodeKind::Element { attrs, .. } => attrs.as_slice(),
            _ => &[],
        }
    }

    pub fn attr(&self, id: NodeId, name: &str) -> Option<&str> {
        self.attrs(id)
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }

    pub fn set_attr(&mut self, id: NodeId, name: String, value: String) {
        if let NodeKind::Element { attrs, .. } = &mut self.nodes[id.0].kind {
            if let Some((_, existing)) = attrs.iter_mut().find(|(k, _)| k == &name) {
                *existing = value;
            } else {
                attrs.push((name, value));
            }
        }
    }

    pub fn remove_attr(&mut self, id: NodeId, name: &str) -> bool {
        if let NodeKind::Element { attrs, .. } = &mut self.nodes[id.0].kind {
            if let Some(pos) = attrs.iter().position(|(k, _)| k == name) {
                attrs.remove(pos);
                return true;
            }
        }
        false
    }

    pub fn child_elements(&self, id: NodeId) -> Vec<NodeId> {
        self.nodes[id.0]
            .children
            .iter()
            .copied()
            .filter(|&cid| self.is_element(cid))
            .collect()
    }

    pub fn find_child(&self, id: NodeId, tag: &str) -> Option<NodeId> {
        self.nodes[id.0]
            .children
            .iter()
            .copied()
            .find(|&cid| self.tag(cid) == Some(tag))
    }

    pub fn findall_path(&self, id: NodeId, path: &str) -> Vec<NodeId> {
        let mut current = vec![id];
        for segment in path.split('/') {
            let mut next = Vec::new();
            for node_id in current {
                for &child in &self.nodes[node_id.0].children {
                    if let Some(child_tag) = self.tag(child) {
                        if segment == "*" || child_tag == segment {
                            next.push(child);
                        }
                    }
                }
            }
            current = next;
        }
        current
    }

    /// Direct leading text content of an element (matching lxml's `element.text`).
    pub fn direct_text(&self, id: NodeId) -> String {
        let mut out = String::new();
        for &child in &self.nodes[id.0].children {
            match &self.nodes[child.0].kind {
                NodeKind::Text(s) => out.push_str(s),
                _ => break,
            }
        }
        out
    }

    /// Concatenation of all descendant text nodes (matching XPath string-value / lxml `itertext`).
    pub fn iter_text(&self, id: NodeId) -> String {
        let mut out = String::new();
        self.collect_text(id, &mut out);
        out
    }

    /// Zero-allocation check whether an element's XPath string-value equals `expected`.
    pub fn text_equals(&self, id: NodeId, expected: &str) -> bool {
        let children = &self.nodes[id.0].children;
        match children.as_slice() {
            [] => expected.is_empty(),
            [only] => match &self.nodes[only.0].kind {
                NodeKind::Text(s) => s == expected,
                NodeKind::Comment(_) | NodeKind::ProcessingInstruction { .. } => {
                    expected.is_empty()
                }
                _ => self.iter_text(id) == expected,
            },
            _ => self.iter_text(id) == expected,
        }
    }

    pub fn text_of(&self, id: Option<NodeId>) -> String {
        match id {
            Some(nid) => self.iter_text(nid).trim().to_string(),
            None => String::new(),
        }
    }

    fn collect_text(&self, id: NodeId, out: &mut String) {
        match &self.nodes[id.0].kind {
            NodeKind::Text(s) => out.push_str(s),
            NodeKind::Document | NodeKind::Element { .. } => {
                for &child in &self.nodes[id.0].children {
                    self.collect_text(child, out);
                }
            }
            NodeKind::Comment(_) | NodeKind::ProcessingInstruction { .. } => {}
        }
    }

    pub fn create_element(
        &mut self,
        tag: impl Into<String>,
        attrs: Vec<(String, String)>,
        line: usize,
    ) -> NodeId {
        self.alloc(Node {
            parent: None,
            children: Vec::new(),
            line,
            kind: NodeKind::Element {
                tag: tag.into(),
                attrs,
            },
        })
    }

    pub fn create_comment(&mut self, text: impl Into<String>) -> NodeId {
        self.alloc(Node {
            parent: None,
            children: Vec::new(),
            line: 0,
            kind: NodeKind::Comment(text.into()),
        })
    }

    pub fn set_element_text(&mut self, id: NodeId, text: String) {
        self.clear_children(id);
        if !text.is_empty() {
            let line = self.line(id);
            self.append_text(id, text, line);
        }
    }

    fn append_text(&mut self, parent: NodeId, text: String, line: usize) {
        if let Some(&last_child) = self.nodes[parent.0].children.last() {
            if let NodeKind::Text(ref mut existing) = self.nodes[last_child.0].kind {
                existing.push_str(&text);
                return;
            }
        }
        let tid = self.alloc(Node {
            parent: Some(parent),
            children: Vec::new(),
            line,
            kind: NodeKind::Text(text),
        });
        self.nodes[parent.0].children.push(tid);
    }

    pub fn append_child(&mut self, parent: NodeId, child: NodeId) {
        self.detach(child);
        self.nodes[child.0].parent = Some(parent);
        self.nodes[parent.0].children.push(child);
    }

    pub fn insert_child(&mut self, parent: NodeId, index: usize, child: NodeId) {
        self.detach(child);
        self.nodes[child.0].parent = Some(parent);
        let len = self.nodes[parent.0].children.len();
        let pos = index.min(len);
        self.nodes[parent.0].children.insert(pos, child);
    }

    pub fn insert_element_at(&mut self, parent: NodeId, elem_index: usize, child: NodeId) {
        let raw_pos = self.element_index_to_raw(parent, elem_index);
        self.insert_child(parent, raw_pos, child);
    }

    fn element_index_to_raw(&self, parent: NodeId, elem_index: usize) -> usize {
        let mut seen = 0usize;
        for (raw_idx, &cid) in self.nodes[parent.0].children.iter().enumerate() {
            if self.is_element(cid) {
                if seen == elem_index {
                    return raw_idx;
                }
                seen += 1;
            }
        }
        self.nodes[parent.0].children.len()
    }

    pub fn child_raw_index(&self, parent: NodeId, child: NodeId) -> Option<usize> {
        self.nodes[parent.0]
            .children
            .iter()
            .position(|&cid| cid == child)
    }

    pub fn detach(&mut self, child: NodeId) {
        if let Some(old_parent) = self.nodes[child.0].parent.take() {
            if let Some(pos) = self.nodes[old_parent.0]
                .children
                .iter()
                .position(|&cid| cid == child)
            {
                self.nodes[old_parent.0].children.remove(pos);
            }
        }
    }

    pub fn remove_node(&mut self, child: NodeId) -> bool {
        if self.nodes[child.0].parent.is_some() {
            self.detach(child);
            true
        } else {
            false
        }
    }

    pub fn clear_children(&mut self, parent: NodeId) {
        let children = std::mem::take(&mut self.nodes[parent.0].children);
        for child in children {
            self.nodes[child.0].parent = None;
        }
    }

    /// Deep-copy a subtree from `source_doc` into `self`, returning the new root `NodeId`.
    pub fn import_subtree(&mut self, source_doc: &Document, source_id: NodeId) -> NodeId {
        let src = source_doc.node(source_id);
        let new_id = self.alloc(Node {
            parent: None,
            children: Vec::new(),
            line: src.line,
            kind: src.kind.clone(),
        });
        let child_ids: Vec<NodeId> = src.children.clone();
        for cid in child_ids {
            let cloned_child = self.import_subtree(source_doc, cid);
            self.append_child(new_id, cloned_child);
        }
        new_id
    }

    /// Collect all element descendants (including `root` if element) in document order.
    pub fn iter_elements(&self, root: NodeId) -> Vec<NodeId> {
        let mut out = Vec::new();
        self.collect_elements(root, &mut out);
        out
    }

    fn collect_elements(&self, id: NodeId, out: &mut Vec<NodeId>) {
        if self.is_element(id) {
            out.push(id);
        }
        for &child in &self.nodes[id.0].children {
            self.collect_elements(child, out);
        }
    }

    /// Render a subtree as indented XML matching `lxml.etree.indent(el, space="  ")`.
    pub fn to_pretty_xml(&self, root: NodeId, xml_declaration: bool) -> String {
        let mut out = String::new();
        if xml_declaration {
            out.push_str("<?xml version='1.0' encoding='utf-8'?>\n");
        }
        self.write_pretty(root, 0, &mut out);
        if xml_declaration {
            out.push('\n');
        }
        out
    }

    fn write_pretty(&self, id: NodeId, depth: usize, out: &mut String) {
        let indent = "  ".repeat(depth);
        match &self.nodes[id.0].kind {
            NodeKind::Comment(text) => {
                out.push_str(&indent);
                out.push_str("<!--");
                out.push_str(text);
                out.push_str("-->");
            }
            NodeKind::ProcessingInstruction { target, content } => {
                out.push_str(&indent);
                out.push_str("<?");
                out.push_str(target);
                if let Some(c) = content {
                    out.push(' ');
                    out.push_str(c);
                }
                out.push_str("?>");
            }
            NodeKind::Element { tag, attrs } => {
                out.push_str(&indent);
                out.push('<');
                out.push_str(tag);
                for (k, v) in attrs {
                    out.push(' ');
                    out.push_str(k);
                    out.push_str("=\"");
                    out.push_str(&escape_xml(v, true));
                    out.push('"');
                }

                let non_ws_children: Vec<NodeId> = self.nodes[id.0]
                    .children
                    .iter()
                    .copied()
                    .filter(|&cid| match &self.nodes[cid.0].kind {
                        NodeKind::Text(s) => !s.trim().is_empty(),
                        _ => true,
                    })
                    .collect();

                let has_structural_children = non_ws_children
                    .iter()
                    .any(|&cid| !matches!(self.nodes[cid.0].kind, NodeKind::Text(_)));

                if non_ws_children.is_empty() {
                    out.push_str("/>");
                    return;
                }

                out.push('>');
                if !has_structural_children {
                    for cid in non_ws_children {
                        if let NodeKind::Text(s) = &self.nodes[cid.0].kind {
                            out.push_str(&escape_xml(s, false));
                        }
                    }
                    out.push_str("</");
                    out.push_str(tag);
                    out.push('>');
                    return;
                }

                out.push('\n');
                for cid in non_ws_children {
                    if let NodeKind::Text(s) = &self.nodes[cid.0].kind {
                        out.push_str(&"  ".repeat(depth + 1));
                        out.push_str(&escape_xml(s.trim(), false));
                        out.push('\n');
                    } else {
                        self.write_pretty(cid, depth + 1, out);
                        out.push('\n');
                    }
                }
                out.push_str(&indent);
                out.push_str("</");
                out.push_str(tag);
                out.push('>');
            }
            NodeKind::Text(s) => {
                out.push_str(&escape_xml(s, false));
            }
            NodeKind::Document => {
                for &cid in &self.nodes[id.0].children {
                    self.write_pretty(cid, depth, out);
                }
            }
        }
    }

    /// Compare two nodes in document order in O(tree depth), without scanning the document.
    pub fn compare_document_order(&self, a: NodeId, b: NodeId) -> std::cmp::Ordering {
        use std::cmp::Ordering;
        if a == b {
            return Ordering::Equal;
        }
        let mut path_a = Vec::with_capacity(8);
        let mut cur = Some(a);
        while let Some(id) = cur {
            path_a.push(id);
            cur = self.nodes[id.0].parent;
        }
        path_a.reverse();

        let mut path_b = Vec::with_capacity(8);
        let mut cur = Some(b);
        while let Some(id) = cur {
            path_b.push(id);
            cur = self.nodes[id.0].parent;
        }
        path_b.reverse();

        let min_len = path_a.len().min(path_b.len());
        for i in 0..min_len {
            if path_a[i] != path_b[i] {
                if i == 0 {
                    return path_a[0].0.cmp(&path_b[0].0);
                }
                let parent = path_a[i - 1];
                let children = &self.nodes[parent.0].children;
                let pos_a = children
                    .iter()
                    .position(|&c| c == path_a[i])
                    .unwrap_or(usize::MAX);
                let pos_b = children
                    .iter()
                    .position(|&c| c == path_b[i])
                    .unwrap_or(usize::MAX);
                return pos_a.cmp(&pos_b);
            }
        }
        path_a.len().cmp(&path_b.len())
    }
}

fn qualified_name(prefix: &str, local: &str) -> String {
    if prefix.is_empty() {
        local.to_string()
    } else {
        format!("{prefix}:{local}")
    }
}

fn build_line_starts(input: &str) -> Vec<usize> {
    let mut starts = vec![0usize];
    for (idx, b) in input.bytes().enumerate() {
        if b == b'\n' {
            starts.push(idx + 1);
        }
    }
    starts
}

fn line_for_offset(starts: &[usize], offset: usize) -> usize {
    match starts.binary_search(&offset) {
        Ok(idx) => idx + 1,
        Err(idx) => idx,
    }
}

fn unescape_xml(raw: &str, line: usize) -> Result<String, XmlSyntaxError> {
    if !raw.contains('&') {
        return Ok(raw.to_string());
    }
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        rest = &rest[amp + 1..];
        let semi = rest.find(';').ok_or_else(|| XmlSyntaxError {
            line,
            message: "EntityRef: expecting ';'".to_string(),
        })?;
        let entity = &rest[..semi];
        rest = &rest[semi + 1..];
        match entity {
            "lt" => out.push('<'),
            "gt" => out.push('>'),
            "amp" => out.push('&'),
            "quot" => out.push('"'),
            "apos" => out.push('\''),
            _ if entity.starts_with("#x") || entity.starts_with("#X") => {
                let code = u32::from_str_radix(&entity[2..], 16).map_err(|_| XmlSyntaxError {
                    line,
                    message: format!("Invalid character reference &#{entity};"),
                })?;
                let ch = char::from_u32(code).ok_or_else(|| XmlSyntaxError {
                    line,
                    message: format!("Invalid Unicode code point {code}"),
                })?;
                out.push(ch);
            }
            _ if entity.starts_with('#') => {
                let code = entity[1..].parse::<u32>().map_err(|_| XmlSyntaxError {
                    line,
                    message: format!("Invalid character reference &#{entity};"),
                })?;
                let ch = char::from_u32(code).ok_or_else(|| XmlSyntaxError {
                    line,
                    message: format!("Invalid Unicode code point {code}"),
                })?;
                out.push(ch);
            }
            _ => {
                return Err(XmlSyntaxError {
                    line,
                    message: format!("Entity '{entity}' not defined"),
                });
            }
        }
    }
    out.push_str(rest);
    Ok(out)
}

fn escape_xml(raw: &str, escape_quotes: bool) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' if escape_quotes => out.push_str("&quot;"),
            _ => out.push(ch),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_bom_and_tracks_line_numbers() {
        let xml = "\u{FEFF}<?xml version=\"1.0\"?>\n<Defs>\n  <StatDef>\n    <defName>A &amp; B</defName>\n  </StatDef>\n</Defs>\n";
        let doc = Document::parse_bytes(xml.as_bytes()).unwrap();
        let root = doc.root_element().unwrap();
        assert_eq!(doc.line(root), 2);
        let stat = doc.find_child(root, "StatDef").unwrap();
        assert_eq!(doc.line(stat), 3);
        let dn = doc.find_child(stat, "defName").unwrap();
        assert_eq!(doc.iter_text(dn), "A & B");
    }

    #[test]
    fn rejects_malformed_xml_with_line_number() {
        let xml = "<Defs>\n  <StatDef>\n    <defName>Broken\n  </StatDef>\n</Defs>";
        let err = Document::parse_str(xml).unwrap_err();
        assert!(err.line >= 3);
    }
}
