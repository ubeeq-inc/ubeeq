//! Retain JSON member order without enabling serde_json preserve_order in
//! downstream crates. Opaque upload IDs retain the original JSON.stringify
//! number spelling and numeric-key enumeration rules.
use serde::{
    Deserialize, Deserializer,
    de::{self, MapAccess, SeqAccess, Visitor},
};
use serde_json::Value;
use std::fmt;
#[derive(Clone, Debug)]
enum Node {
    Null,
    Bool(bool),
    Number(f64),
    String(String),
    Array(Vec<Node>),
    Object(Vec<(String, Node)>),
}
impl<'de> Deserialize<'de> for Node {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Node;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a JSON value")
            }
            fn visit_unit<E: de::Error>(self) -> Result<Node, E> {
                Ok(Node::Null)
            }
            fn visit_bool<E: de::Error>(self, v: bool) -> Result<Node, E> {
                Ok(Node::Bool(v))
            }
            fn visit_i64<E: de::Error>(self, v: i64) -> Result<Node, E> {
                Ok(Node::Number(v as f64))
            }
            fn visit_u64<E: de::Error>(self, v: u64) -> Result<Node, E> {
                Ok(Node::Number(v as f64))
            }
            fn visit_f64<E: de::Error>(self, v: f64) -> Result<Node, E> {
                Ok(Node::Number(v))
            }
            fn visit_str<E: de::Error>(self, v: &str) -> Result<Node, E> {
                Ok(Node::String(v.into()))
            }
            fn visit_string<E: de::Error>(self, v: String) -> Result<Node, E> {
                Ok(Node::String(v))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut a: A) -> Result<Node, A::Error> {
                let mut v = Vec::new();
                while let Some(n) = a.next_element()? {
                    v.push(n);
                }
                Ok(Node::Array(v))
            }
            fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> Result<Node, A::Error> {
                let mut fields: Vec<(String, Node)> = Vec::new();
                while let Some((k, v)) = a.next_entry()? {
                    if let Some((_, old)) = fields.iter_mut().find(|(key, _)| *key == k) {
                        *old = v;
                    } else {
                        fields.push((k, v));
                    }
                }
                Ok(Node::Object(fields))
            }
        }
        d.deserialize_any(V)
    }
}
fn index(s: &str) -> Option<u32> {
    let n = s.parse::<u32>().ok()?;
    (n < u32::MAX && n.to_string() == s).then_some(n)
}
impl Node {
    fn write(&self, out: &mut String) {
        match self {
            Self::Null => out.push_str("null"),
            Self::Bool(v) => out.push_str(if *v { "true" } else { "false" }),
            Self::Number(v) => out.push_str(ryu_js::Buffer::new().format(*v)),
            Self::String(s) => out.push_str(&serde_json::to_string(s).expect("string")),
            Self::Array(v) => {
                out.push('[');
                for (i, n) in v.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    n.write(out);
                }
                out.push(']');
            }
            Self::Object(v) => {
                let mut fields = v.iter().collect::<Vec<_>>();
                fields.sort_by(|(a, _), (b, _)| match (index(a), index(b)) {
                    (Some(a), Some(b)) => a.cmp(&b),
                    (Some(_), None) => std::cmp::Ordering::Less,
                    (None, Some(_)) => std::cmp::Ordering::Greater,
                    _ => std::cmp::Ordering::Equal,
                });
                out.push('{');
                for (i, (k, n)) in fields.into_iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    out.push_str(&serde_json::to_string(k).expect("key"));
                    out.push(':');
                    n.write(out);
                }
                out.push('}');
            }
        }
    }
}
#[derive(Clone, Debug)]
pub struct Document {
    node: Node,
    value: Value,
}
impl Document {
    pub fn parse(json: &str) -> Result<Self, serde_json::Error> {
        let node: Node = serde_json::from_str(json)?;
        let mut text = String::new();
        node.write(&mut text);
        let value = serde_json::from_str(&text)?;
        Ok(Self { node, value })
    }
    pub fn value(&self) -> &Value {
        &self.value
    }
    pub fn stringify(&self) -> String {
        let mut out = String::new();
        self.node.write(&mut out);
        out
    }
    pub(crate) fn set(&mut self, key: &str, value: Value) {
        let node = serde_json::from_value(value.clone()).expect("JSON node");
        if let Node::Object(fields) = &mut self.node {
            if let Some((_, old)) = fields.iter_mut().find(|(k, _)| k == key) {
                *old = node;
            } else {
                fields.push((key.into(), node));
            }
        }
        self.value[key] = value;
    }
    pub(crate) fn remove(&mut self, key: &str) {
        if let Node::Object(fields) = &mut self.node {
            fields.retain(|(k, _)| k != key);
        }
        if let Some(o) = self.value.as_object_mut() {
            o.remove(key);
        }
    }
}
impl std::ops::Index<&str> for Document {
    type Output = Value;
    fn index(&self, key: &str) -> &Value {
        &self.value[key]
    }
}
