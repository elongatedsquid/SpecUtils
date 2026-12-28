// Ported from: SpecUtils/RapidXmlUtils.hpp (permissive byte-oriented XML DOM over quick-xml)

use std::borrow::Cow;

use quick_xml::Reader;
use quick_xml::events::Event;
use quick_xml::events::attributes::Attributes;

use crate::string_algo::iequals_ascii;
use crate::{Result, SpecUtilsError};

/// An XML element node with attributes, direct text value, and ordered child elements,
/// modeled on RapidXML's DOM semantics used throughout SpecUtils.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct XmlNode {
    /// Tag name (including any namespace prefix as written, e.g. `"n42:Spectrum"`).
    pub name: String,
    /// Element text content (first/concatenated text or CDATA payload).
    pub value: String,
    /// Ordered `(name, unescaped_value)` attributes.
    pub attributes: Vec<(String, String)>,
    /// Ordered child elements.
    pub children: Vec<XmlNode>,
}

/// Unescapes standard XML entities (`&amp;`, `&lt;`, `&gt;`, `&quot;`, `&apos;`, `&#N;`, `&#xH;`)
/// directly into `out`, avoiding intermediate allocations.
pub fn unescape_xml_into(bytes: &[u8], out: &mut String) {
    if !bytes.contains(&b'&') {
        match std::str::from_utf8(bytes) {
            Ok(s) => out.push_str(s),
            Err(_) => out.push_str(&String::from_utf8_lossy(bytes)),
        }
        return;
    }
    let s = String::from_utf8_lossy(bytes);
    out.reserve(s.len());
    let mut rest = s.as_ref();
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let after = &rest[amp + 1..];
        if let Some(semi) = after.find(';') {
            let entity = &after[..semi];
            let decoded = match entity {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                _ if entity.starts_with("#x") || entity.starts_with("#X") => {
                    u32::from_str_radix(&entity[2..], 16)
                        .ok()
                        .and_then(char::from_u32)
                }
                _ if entity.starts_with('#') => {
                    entity[1..].parse::<u32>().ok().and_then(char::from_u32)
                }
                _ => None,
            };
            if let Some(ch) = decoded {
                out.push(ch);
                rest = &after[semi + 1..];
                continue;
            }
        }
        out.push('&');
        rest = after;
    }
    out.push_str(rest);
}

/// Unescapes standard XML entities (`&amp;`, `&lt;`, `&gt;`, `&quot;`, `&apos;`, `&#N;`, `&#xH;`).
pub fn unescape_xml(bytes: &[u8]) -> String {
    if !bytes.contains(&b'&') {
        return match std::str::from_utf8(bytes) {
            Ok(s) => s.to_owned(),
            Err(_) => String::from_utf8_lossy(bytes).into_owned(),
        };
    }
    let mut out = String::with_capacity(bytes.len());
    unescape_xml_into(bytes, &mut out);
    out
}

/// Escapes XML text content (`&`, `<`, `>`).
pub fn escape_xml_text(s: &str, out: &mut String) {
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(ch),
        }
    }
}

/// Escapes XML attribute value (`&`, `<`, `>`, `"`).
pub fn escape_xml_attr(s: &str, out: &mut String) {
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(ch),
        }
    }
}

impl XmlNode {
    /// Creates a new element with `name`.
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            value: String::new(),
            attributes: Vec::new(),
            children: Vec::new(),
        }
    }

    /// Creates a new element with `name` and text `value`.
    pub fn with_value(name: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            value: value.into(),
            attributes: Vec::new(),
            children: Vec::new(),
        }
    }

    /// Appends an attribute.
    pub fn add_attr(&mut self, name: impl Into<String>, value: impl Into<String>) -> &mut Self {
        self.attributes.push((name.into(), value.into()));
        self
    }

    /// Appends a child element.
    pub fn append_child(&mut self, child: XmlNode) -> &mut XmlNode {
        self.children.push(child);
        let idx = self.children.len() - 1;
        &mut self.children[idx]
    }

    /// Prepends a child element at index 0.
    pub fn prepend_child(&mut self, child: XmlNode) -> &mut XmlNode {
        self.children.insert(0, child);
        &mut self.children[0]
    }

    /// Case-sensitive name comparison.
    pub fn name_eq(&self, name: &str) -> bool {
        self.name == name
    }

    /// ASCII case-insensitive name comparison.
    pub fn name_ieq(&self, name: &str) -> bool {
        iequals_ascii(&self.name, name)
    }

    /// Case-sensitive value comparison.
    pub fn value_eq(&self, val: &str) -> bool {
        self.value == val
    }

    /// ASCII case-insensitive value comparison.
    pub fn value_ieq(&self, val: &str) -> bool {
        iequals_ascii(&self.value, val)
    }

    /// Returns the local name after any `prefix:`.
    pub fn local_name(&self) -> &str {
        match self.name.find(':') {
            Some(i) => &self.name[i + 1..],
            None => &self.name,
        }
    }

    /// Returns the namespace prefix including trailing `:` (e.g. `"n42:"`), or `""` if none.
    pub fn namespace_prefix(&self) -> &str {
        match self.name.find(':') {
            Some(i) => &self.name[..=i],
            None => "",
        }
    }

    /// Finds the first direct child matching `name` (case-sensitive).
    pub fn first_node(&self, name: &str) -> Option<&XmlNode> {
        self.children.iter().find(|c| c.name == name)
    }

    /// Finds the first direct child matching `name` (ASCII case-insensitive).
    pub fn first_inode(&self, name: &str) -> Option<&XmlNode> {
        self.children.iter().find(|c| iequals_ascii(&c.name, name))
    }

    /// Finds the first direct child matching `name` or `{ns}{name}` (namespace-optional).
    pub fn first_node_nso(&self, name: &str, ns: &str, case_sensitive: bool) -> Option<&XmlNode> {
        let found = if case_sensitive {
            self.first_node(name)
        } else {
            self.first_inode(name)
        };
        if found.is_some() || ns.len() < 2 {
            return found;
        }
        let target_len = ns.len() + name.len();
        if case_sensitive {
            self.children.iter().find(|c| {
                c.name.len() == target_len
                    && c.name.as_bytes().starts_with(ns.as_bytes())
                    && &c.name.as_bytes()[ns.len()..] == name.as_bytes()
            })
        } else {
            self.children.iter().find(|c| {
                c.name.len() == target_len
                    && c.name.as_bytes()[..ns.len()].eq_ignore_ascii_case(ns.as_bytes())
                    && c.name.as_bytes()[ns.len()..].eq_ignore_ascii_case(name.as_bytes())
            })
        }
    }

    /// Iterates over all direct children matching `name` (case-sensitive).
    pub fn children_named<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a XmlNode> {
        self.children.iter().filter(move |c| c.name == name)
    }

    /// Iterates over all direct children matching `name` (ASCII case-insensitive).
    pub fn children_inamed<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a XmlNode> {
        self.children
            .iter()
            .filter(move |c| iequals_ascii(&c.name, name))
    }

    /// Iterates over all direct children matching `name` or `{ns}{name}`.
    pub fn children_named_nso<'a>(
        &'a self,
        name: &'a str,
        ns: &'a str,
        case_sensitive: bool,
    ) -> impl Iterator<Item = &'a XmlNode> {
        let has_ns = ns.len() >= 2;
        let target_len = ns.len() + name.len();
        self.children.iter().filter(move |c| {
            let direct = if case_sensitive {
                c.name == name
            } else {
                iequals_ascii(&c.name, name)
            };
            if direct {
                return true;
            }
            if has_ns && c.name.len() == target_len {
                if case_sensitive {
                    c.name.as_bytes().starts_with(ns.as_bytes())
                        && &c.name.as_bytes()[ns.len()..] == name.as_bytes()
                } else {
                    c.name.as_bytes()[..ns.len()].eq_ignore_ascii_case(ns.as_bytes())
                        && c.name.as_bytes()[ns.len()..].eq_ignore_ascii_case(name.as_bytes())
                }
            } else {
                false
            }
        })
    }

    /// Finds the first attribute matching `name` (case-sensitive).
    pub fn first_attr(&self, name: &str) -> Option<&str> {
        self.attributes
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }

    /// Finds the first attribute matching `name` (ASCII case-insensitive).
    pub fn first_iattr(&self, name: &str) -> Option<&str> {
        self.attributes
            .iter()
            .find(|(k, _)| iequals_ascii(k, name))
            .map(|(_, v)| v.as_str())
    }

    /// Serializes this node and its subtree to an XML string.
    pub fn write_xml(&self, out: &mut String, indent: Option<usize>) {
        self.write_xml_inner(out, indent, 0);
    }

    fn write_xml_inner(&self, out: &mut String, indent: Option<usize>, depth: usize) {
        if let Some(step) = indent {
            for _ in 0..(depth * step) {
                out.push(' ');
            }
        }
        out.push('<');
        out.push_str(&self.name);
        for (k, v) in &self.attributes {
            out.push(' ');
            out.push_str(k);
            out.push_str("=\"");
            escape_xml_attr(v, out);
            out.push('"');
        }
        if self.children.is_empty() && self.value.is_empty() {
            out.push_str("/>");
            if indent.is_some() {
                out.push('\n');
            }
            return;
        }
        out.push('>');
        if !self.value.is_empty() {
            escape_xml_text(&self.value, out);
        }
        if !self.children.is_empty() {
            if indent.is_some() {
                out.push('\n');
            }
            for child in &self.children {
                child.write_xml_inner(out, indent, depth + 1);
            }
            if let Some(step) = indent {
                for _ in 0..(depth * step) {
                    out.push(' ');
                }
            }
        }
        out.push_str("</");
        out.push_str(&self.name);
        out.push('>');
        if indent.is_some() {
            out.push('\n');
        }
    }
}

/// Parses an XML byte slice into its root [`XmlNode`] using permissive `quick-xml` parsing
/// (handling UTF-8 BOM, non-UTF-8 bytes, undeclared namespaces, comments, PIs, and CDATA).
pub fn parse_xml(mut data: &[u8]) -> Result<XmlNode> {
    // Strip optional UTF-8 BOM.
    if data.starts_with(&[0xEF, 0xBB, 0xBF]) {
        data = &data[3..];
    }

    let mut reader = Reader::from_reader(data);
    reader.config_mut().trim_text(false);
    reader.config_mut().check_end_names = false;
    reader.config_mut().expand_empty_elements = false;

    let mut stack: Vec<XmlNode> = Vec::with_capacity(16);
    let mut root: Option<XmlNode> = None;

    let bytes_to_string = |b: &[u8]| -> String {
        match std::str::from_utf8(b) {
            Ok(s) => s.to_owned(),
            Err(_) => String::from_utf8_lossy(b).into_owned(),
        }
    };

    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => {
                let mut node = XmlNode::new(bytes_to_string(e.name().as_ref()));
                for attr in e.attributes().flatten() {
                    let k = bytes_to_string(attr.key.as_ref());
                    let v = unescape_xml(attr.value.as_ref());
                    node.attributes.push((k, v));
                }
                stack.push(node);
            }
            Ok(Event::Empty(e)) => {
                let mut node = XmlNode::new(bytes_to_string(e.name().as_ref()));
                for attr in e.attributes().flatten() {
                    let k = bytes_to_string(attr.key.as_ref());
                    let v = unescape_xml(attr.value.as_ref());
                    node.attributes.push((k, v));
                }
                if let Some(parent) = stack.last_mut() {
                    parent.children.push(node);
                } else if root.is_none() {
                    root = Some(node);
                }
            }
            Ok(Event::Text(e)) => {
                if let Some(cur) = stack.last_mut()
                    && cur.children.is_empty()
                {
                    unescape_xml_into(e.as_ref(), &mut cur.value);
                }
            }
            Ok(Event::GeneralRef(e)) => {
                if let Some(cur) = stack.last_mut()
                    && cur.children.is_empty()
                {
                    decode_general_ref_into(e.as_ref(), &mut cur.value);
                }
            }
            Ok(Event::CData(e)) => {
                if let Some(cur) = stack.last_mut()
                    && cur.children.is_empty()
                {
                    match std::str::from_utf8(e.as_ref()) {
                        Ok(s) => cur.value.push_str(s),
                        Err(_) => cur.value.push_str(&String::from_utf8_lossy(e.as_ref())),
                    }
                }
            }
            Ok(Event::End(_)) => {
                if let Some(node) = stack.pop() {
                    if let Some(parent) = stack.last_mut() {
                        parent.children.push(node);
                    } else if root.is_none() {
                        root = Some(node);
                    }
                }
            }
            Ok(Event::Eof) => break,
            Ok(_) => {}
            Err(err) => {
                return Err(SpecUtilsError::Xml(format!("XML parse error: {err}")));
            }
        }
    }

    // If truncated without closing tag, unwind stack to recover root if possible.
    while stack.len() > 1 {
        if let Some(node) = stack.pop()
            && let Some(parent) = stack.last_mut()
        {
            parent.children.push(node);
        }
    }
    if root.is_none() {
        root = stack.pop();
    }

    root.ok_or_else(|| SpecUtilsError::Xml("No root XML element found".to_owned()))
}

// ============================================================================
// Zero-copy borrowed XML arena & unified XmlElem trait for fast N42 decoding
// ============================================================================

const NONE_NODE: u32 = u32::MAX;

/// Unified read-only element interface implemented for both owned `&XmlNode` and zero-copy
/// borrowed [`ArenaNodeRef`], enabling N42 decoders to run without heap-allocating DOM strings.
pub(crate) trait XmlElem<'a>: Copy + Send + Sync {
    type ChildIter: Iterator<Item = Self> + 'a;
    type AttrIter: Iterator<Item = (&'a str, &'a str)> + 'a;

    fn name(self) -> &'a str;
    fn value(self) -> &'a str;
    fn has_children(self) -> bool;
    fn first_child(self) -> Option<Self>;
    fn children(self) -> Self::ChildIter;
    fn attrs(self) -> Self::AttrIter;
    fn node_id(self) -> usize;
    fn to_owned_xml_node(self) -> XmlNode;

    #[inline]
    fn name_eq(self, name: &str) -> bool {
        self.name() == name
    }

    #[inline]
    fn name_ieq(self, name: &str) -> bool {
        iequals_ascii(self.name(), name)
    }

    #[inline]
    fn value_ieq(self, val: &str) -> bool {
        iequals_ascii(self.value(), val)
    }

    #[inline]
    fn first_node(self, name: &str) -> Option<Self> {
        self.children().find(|c| c.name() == name)
    }

    #[inline]
    fn first_inode(self, name: &str) -> Option<Self> {
        self.children().find(|c| iequals_ascii(c.name(), name))
    }

    #[inline]
    fn first_node_nso(self, name: &str, ns: &str, case_sensitive: bool) -> Option<Self> {
        let found = if case_sensitive {
            self.first_node(name)
        } else {
            self.first_inode(name)
        };
        if found.is_some() || ns.len() < 2 {
            return found;
        }
        let target_len = ns.len() + name.len();
        if case_sensitive {
            self.children().find(|c| {
                let cn = c.name();
                cn.len() == target_len
                    && cn.as_bytes().starts_with(ns.as_bytes())
                    && &cn.as_bytes()[ns.len()..] == name.as_bytes()
            })
        } else {
            self.children().find(|c| {
                let cn = c.name();
                cn.len() == target_len
                    && cn.as_bytes()[..ns.len()].eq_ignore_ascii_case(ns.as_bytes())
                    && cn.as_bytes()[ns.len()..].eq_ignore_ascii_case(name.as_bytes())
            })
        }
    }

    #[inline]
    fn children_named<'b>(self, name: &'b str) -> impl Iterator<Item = Self> + 'b
    where
        'a: 'b,
    {
        self.children().filter(move |c| c.name() == name)
    }

    #[inline]
    fn first_attr(self, name: &str) -> Option<&'a str> {
        self.attrs().find(|(k, _)| *k == name).map(|(_, v)| v)
    }

    #[inline]
    fn first_iattr(self, name: &str) -> Option<&'a str> {
        self.attrs()
            .find(|(k, _)| iequals_ascii(k, name))
            .map(|(_, v)| v)
    }
}

/// Attribute iterator over an owned [`XmlNode`].
pub(crate) struct OwnedAttrIter<'a>(std::slice::Iter<'a, (String, String)>);

impl<'a> Iterator for OwnedAttrIter<'a> {
    type Item = (&'a str, &'a str);

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        self.0.next().map(|(k, v)| (k.as_str(), v.as_str()))
    }
}

impl<'a> XmlElem<'a> for &'a XmlNode {
    type ChildIter = std::slice::Iter<'a, XmlNode>;
    type AttrIter = OwnedAttrIter<'a>;

    #[inline]
    fn name(self) -> &'a str {
        self.name.as_str()
    }

    #[inline]
    fn value(self) -> &'a str {
        self.value.as_str()
    }

    #[inline]
    fn has_children(self) -> bool {
        !self.children.is_empty()
    }

    #[inline]
    fn first_child(self) -> Option<Self> {
        self.children.first()
    }

    #[inline]
    fn children(self) -> Self::ChildIter {
        self.children.iter()
    }

    #[inline]
    fn attrs(self) -> Self::AttrIter {
        OwnedAttrIter(self.attributes.iter())
    }

    #[inline]
    fn node_id(self) -> usize {
        self as *const XmlNode as usize
    }

    fn to_owned_xml_node(self) -> XmlNode {
        self.clone()
    }
}

struct ArenaNode<'a> {
    name: Cow<'a, str>,
    value: Cow<'a, str>,
    attr_start: u32,
    attr_len: u32,
    first_child: u32,
    last_child: u32,
    next_sibling: u32,
}

/// Flat-arena XML DOM storing tag names, attributes, and text as zero-copy `Cow<'a, str>` slices
/// into the source byte buffer wherever valid UTF-8 and free of entities.
pub(crate) struct XmlArena<'a> {
    nodes: Vec<ArenaNode<'a>>,
    attrs: Vec<(Cow<'a, str>, Cow<'a, str>)>,
    roots: Vec<u32>,
}

impl<'a> XmlArena<'a> {
    #[inline]
    pub(crate) fn root_refs(&'a self) -> Vec<ArenaNodeRef<'a>> {
        self.roots
            .iter()
            .map(|&idx| ArenaNodeRef { arena: self, idx })
            .collect()
    }

    #[inline]
    fn link_child(&mut self, parent_idx: u32, child_idx: u32) {
        let p = &mut self.nodes[parent_idx as usize];
        if p.first_child == NONE_NODE {
            p.first_child = child_idx;
            p.last_child = child_idx;
        } else {
            let prev_last = p.last_child;
            p.last_child = child_idx;
            self.nodes[prev_last as usize].next_sibling = child_idx;
        }
    }
}

/// Lightweight `Copy` handle referencing a node inside an [`XmlArena`].
#[derive(Clone, Copy)]
pub(crate) struct ArenaNodeRef<'a> {
    arena: &'a XmlArena<'a>,
    idx: u32,
}

/// Child iterator for [`ArenaNodeRef`].
pub(crate) struct ArenaChildIter<'a> {
    arena: &'a XmlArena<'a>,
    cur: u32,
}

impl<'a> Iterator for ArenaChildIter<'a> {
    type Item = ArenaNodeRef<'a>;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        if self.cur == NONE_NODE {
            return None;
        }
        let idx = self.cur;
        self.cur = self.arena.nodes[idx as usize].next_sibling;
        Some(ArenaNodeRef {
            arena: self.arena,
            idx,
        })
    }
}

/// Attribute iterator for [`ArenaNodeRef`].
pub(crate) struct ArenaAttrIter<'a>(std::slice::Iter<'a, (Cow<'a, str>, Cow<'a, str>)>);

impl<'a> Iterator for ArenaAttrIter<'a> {
    type Item = (&'a str, &'a str);

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        self.0.next().map(|(k, v)| (k.as_ref(), v.as_ref()))
    }
}

impl<'a> XmlElem<'a> for ArenaNodeRef<'a> {
    type ChildIter = ArenaChildIter<'a>;
    type AttrIter = ArenaAttrIter<'a>;

    #[inline]
    fn name(self) -> &'a str {
        self.arena.nodes[self.idx as usize].name.as_ref()
    }

    #[inline]
    fn value(self) -> &'a str {
        self.arena.nodes[self.idx as usize].value.as_ref()
    }

    #[inline]
    fn has_children(self) -> bool {
        self.arena.nodes[self.idx as usize].first_child != NONE_NODE
    }

    #[inline]
    fn first_child(self) -> Option<Self> {
        let fc = self.arena.nodes[self.idx as usize].first_child;
        (fc != NONE_NODE).then_some(ArenaNodeRef {
            arena: self.arena,
            idx: fc,
        })
    }

    #[inline]
    fn children(self) -> Self::ChildIter {
        ArenaChildIter {
            arena: self.arena,
            cur: self.arena.nodes[self.idx as usize].first_child,
        }
    }

    #[inline]
    fn attrs(self) -> Self::AttrIter {
        let node = &self.arena.nodes[self.idx as usize];
        let start = node.attr_start as usize;
        let end = start + node.attr_len as usize;
        ArenaAttrIter(self.arena.attrs[start..end].iter())
    }

    #[inline]
    fn node_id(self) -> usize {
        self.idx as usize
    }

    fn to_owned_xml_node(self) -> XmlNode {
        let mut out = XmlNode::with_value(self.name(), self.value());
        for (k, v) in self.attrs() {
            out.add_attr(k, v);
        }
        for c in self.children() {
            out.children.push(c.to_owned_xml_node());
        }
        out
    }
}

#[inline]
fn is_xml_ws(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\r' | b'\n')
}

#[inline]
fn trim_xml_ws_start_bytes(mut b: &[u8]) -> &[u8] {
    while let Some(&first) = b.first() {
        if is_xml_ws(first) {
            b = &b[1..];
        } else {
            break;
        }
    }
    b
}

#[inline]
fn trim_xml_ws_cow(cow: &mut Cow<'_, str>) {
    match cow {
        Cow::Borrowed(s) => {
            *s = s.trim_matches([' ', '\t', '\r', '\n']);
        }
        Cow::Owned(s) => {
            if s.is_empty() {
                return;
            }
            let bytes = s.as_bytes();
            let mut end = bytes.len();
            while end > 0 && is_xml_ws(bytes[end - 1]) {
                end -= 1;
            }
            if end < bytes.len() {
                s.truncate(end);
            }
            let bytes = s.as_bytes();
            let mut start = 0usize;
            while start < bytes.len() && is_xml_ws(bytes[start]) {
                start += 1;
            }
            if start > 0 {
                s.drain(..start);
            }
        }
    }
}

#[inline]
fn bytes_to_cow_unescaped<'a>(bytes: &'a [u8]) -> Cow<'a, str> {
    if !bytes.contains(&b'&') {
        match std::str::from_utf8(bytes) {
            Ok(s) => Cow::Borrowed(s),
            Err(_) => Cow::Owned(String::from_utf8_lossy(bytes).into_owned()),
        }
    } else {
        let mut out = String::with_capacity(bytes.len());
        unescape_xml_into(bytes, &mut out);
        Cow::Owned(out)
    }
}

fn decode_general_ref_into(entity: &[u8], out: &mut String) {
    let name = String::from_utf8_lossy(entity);
    let decoded = match name.as_ref() {
        "amp" => Some('&'),
        "lt" => Some('<'),
        "gt" => Some('>'),
        "quot" => Some('"'),
        "apos" => Some('\''),
        s if s.starts_with("#x") || s.starts_with("#X") => u32::from_str_radix(&s[2..], 16)
            .ok()
            .and_then(char::from_u32),
        s if s.starts_with('#') => s[1..].parse::<u32>().ok().and_then(char::from_u32),
        _ => None,
    };
    match decoded {
        Some(ch) => out.push(ch),
        None => {
            out.push('&');
            out.push_str(&name);
            out.push(';');
        }
    }
}

fn push_arena_start_or_empty<'a>(
    arena: &mut XmlArena<'a>,
    data: &'a [u8],
    e: &quick_xml::events::BytesStart<'_>,
    end_pos: usize,
    closing_len: usize,
) -> u32 {
    let attr_start = arena.attrs.len() as u32;
    let raw_len = e.len();
    let name_len = e.name().as_ref().len();

    let borrowed_tag = end_pos
        .checked_sub(closing_len + raw_len)
        .and_then(|start| data.get(start..start + raw_len))
        .filter(|cand| *cand == e.as_ref())
        .and_then(|cand| std::str::from_utf8(cand).ok());

    let name = if let Some(tag_str) = borrowed_tag {
        if name_len < tag_str.len() {
            let mut iter = Attributes::new(tag_str, name_len);
            iter.with_checks(false);
            for attr in iter.flatten() {
                let k = match std::str::from_utf8(attr.key.into_inner()) {
                    Ok(ks) => Cow::Borrowed(ks),
                    Err(_) => {
                        Cow::Owned(String::from_utf8_lossy(attr.key.into_inner()).into_owned())
                    }
                };
                let v = match attr.value {
                    Cow::Borrowed(vb) => bytes_to_cow_unescaped(vb),
                    Cow::Owned(vb) => Cow::Owned(unescape_xml(&vb)),
                };
                arena.attrs.push((k, v));
            }
        }
        Cow::Borrowed(&tag_str[..name_len])
    } else {
        let owned_name = match std::str::from_utf8(e.name().as_ref()) {
            Ok(s) => s.to_owned(),
            Err(_) => String::from_utf8_lossy(e.name().as_ref()).into_owned(),
        };
        for attr in e.attributes().flatten() {
            let k = match std::str::from_utf8(attr.key.as_ref()) {
                Ok(ks) => ks.to_owned(),
                Err(_) => String::from_utf8_lossy(attr.key.as_ref()).into_owned(),
            };
            let v = unescape_xml(attr.value.as_ref());
            arena.attrs.push((Cow::Owned(k), Cow::Owned(v)));
        }
        Cow::Owned(owned_name)
    };

    let attr_len = (arena.attrs.len() as u32) - attr_start;
    let idx = arena.nodes.len() as u32;
    arena.nodes.push(ArenaNode {
        name,
        value: Cow::Borrowed(""),
        attr_start,
        attr_len,
        first_child: NONE_NODE,
        last_child: NONE_NODE,
        next_sibling: NONE_NODE,
    });
    idx
}

/// Permissive zero-copy XML parser into a flat [`XmlArena`], matching RapidXML's
/// `parse_trim_whitespace | allow_sloppy_parse` semantics (including `GeneralRef` entities and
/// multiple top-level sibling elements).
pub(crate) fn parse_n42_xml_arena<'a>(mut data: &'a [u8]) -> Result<XmlArena<'a>> {
    if data.starts_with(&[0xEF, 0xBB, 0xBF]) {
        data = &data[3..];
    }

    let mut reader = Reader::from_reader(data);
    reader.config_mut().trim_text(false);
    reader.config_mut().check_end_names = false;
    reader.config_mut().expand_empty_elements = false;

    let est_nodes = (data.len() / 96).clamp(16, 65536);
    let mut arena = XmlArena {
        nodes: Vec::with_capacity(est_nodes),
        attrs: Vec::with_capacity(est_nodes),
        roots: Vec::with_capacity(2),
    };
    let mut stack: Vec<u32> = Vec::with_capacity(16);

    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => {
                let end_pos = reader.buffer_position() as usize;
                if let Some(&parent_idx) = stack.last() {
                    let parent = &mut arena.nodes[parent_idx as usize];
                    if parent.first_child == NONE_NODE {
                        trim_xml_ws_cow(&mut parent.value);
                    }
                }
                let idx = push_arena_start_or_empty(&mut arena, data, &e, end_pos, 1);
                stack.push(idx);
            }
            Ok(Event::Empty(e)) => {
                let end_pos = reader.buffer_position() as usize;
                let idx = push_arena_start_or_empty(&mut arena, data, &e, end_pos, 2);
                if let Some(&parent_idx) = stack.last() {
                    let parent = &mut arena.nodes[parent_idx as usize];
                    if parent.first_child == NONE_NODE {
                        trim_xml_ws_cow(&mut parent.value);
                    }
                    arena.link_child(parent_idx, idx);
                } else {
                    arena.roots.push(idx);
                }
            }
            Ok(Event::Text(e)) => {
                if let Some(&cur_idx) = stack.last() {
                    let cur = &mut arena.nodes[cur_idx as usize];
                    if cur.first_child == NONE_NODE {
                        match e.into_inner() {
                            Cow::Borrowed(raw) => {
                                if cur.value.is_empty() {
                                    let trimmed = trim_xml_ws_start_bytes(raw);
                                    if !trimmed.is_empty() {
                                        cur.value = bytes_to_cow_unescaped(trimmed);
                                    }
                                } else {
                                    unescape_xml_into(raw, cur.value.to_mut());
                                }
                            }
                            Cow::Owned(raw) => {
                                if cur.value.is_empty() {
                                    let trimmed = trim_xml_ws_start_bytes(&raw);
                                    if !trimmed.is_empty() {
                                        unescape_xml_into(trimmed, cur.value.to_mut());
                                    }
                                } else {
                                    unescape_xml_into(&raw, cur.value.to_mut());
                                }
                            }
                        }
                    }
                }
            }
            Ok(Event::GeneralRef(e)) => {
                if let Some(&cur_idx) = stack.last() {
                    let cur = &mut arena.nodes[cur_idx as usize];
                    if cur.first_child == NONE_NODE {
                        decode_general_ref_into(e.as_ref(), cur.value.to_mut());
                    }
                }
            }
            Ok(Event::CData(e)) => {
                if let Some(&cur_idx) = stack.last() {
                    let cur = &mut arena.nodes[cur_idx as usize];
                    if cur.first_child == NONE_NODE {
                        match e.into_inner() {
                            Cow::Borrowed(raw) => {
                                if cur.value.is_empty() {
                                    cur.value = match std::str::from_utf8(raw) {
                                        Ok(s) => Cow::Borrowed(s),
                                        Err(_) => {
                                            Cow::Owned(String::from_utf8_lossy(raw).into_owned())
                                        }
                                    };
                                } else {
                                    match std::str::from_utf8(raw) {
                                        Ok(s) => cur.value.to_mut().push_str(s),
                                        Err(_) => cur
                                            .value
                                            .to_mut()
                                            .push_str(&String::from_utf8_lossy(raw)),
                                    }
                                }
                            }
                            Cow::Owned(raw) => match std::str::from_utf8(&raw) {
                                Ok(s) => cur.value.to_mut().push_str(s),
                                Err(_) => {
                                    cur.value.to_mut().push_str(&String::from_utf8_lossy(&raw))
                                }
                            },
                        }
                    }
                }
            }
            Ok(Event::End(_)) => {
                if let Some(idx) = stack.pop() {
                    trim_xml_ws_cow(&mut arena.nodes[idx as usize].value);
                    if let Some(&parent_idx) = stack.last() {
                        arena.link_child(parent_idx, idx);
                    } else {
                        arena.roots.push(idx);
                    }
                }
            }
            Ok(Event::Eof) => break,
            Ok(_) => {}
            Err(err) => {
                if !arena.roots.is_empty() {
                    break;
                }
                return Err(SpecUtilsError::Xml(format!("XML parse error: {err}")));
            }
        }
    }

    while let Some(idx) = stack.pop() {
        trim_xml_ws_cow(&mut arena.nodes[idx as usize].value);
        if let Some(&parent_idx) = stack.last() {
            arena.link_child(parent_idx, idx);
        } else {
            arena.roots.push(idx);
        }
    }

    if arena.roots.is_empty() {
        return Err(SpecUtilsError::Xml("No root XML element found".to_owned()));
    }

    Ok(arena)
}
