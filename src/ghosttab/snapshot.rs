//! Accessibility snapshot with stable refs (GhostTab `observe/snapshot`
//! BuildSnapshot, ported). Refs `e0, e1, …` are given in tree order and map to
//! Chrome backend DOM node ids, so later actions hit exactly the node the model
//! saw. Child frames are merged under their owner `<iframe>`.

use serde_json::Value;
use std::collections::{HashMap, HashSet};

/// Fixed-width mask: a length-proportional one would leak the password length.
pub const MASKED: &str = "••••••••";

const INTERACTIVE: &[&str] = &[
    "button",
    "link",
    "textbox",
    "searchbox",
    "combobox",
    "listbox",
    "option",
    "checkbox",
    "radio",
    "switch",
    "slider",
    "spinbutton",
    "menuitem",
    "menuitemcheckbox",
    "menuitemradio",
    "tab",
    "treeitem",
    "iframe",
    "Iframe",
];
/// Content-bearing roles kept by the interactive filter so the tree is usable
/// without a separate text read.
const CONTEXT: &[&str] = &[
    "heading",
    "image",
    "cell",
    "columnheader",
    "rowheader",
    "caption",
    "figure",
];

#[derive(Debug, Clone, Default)]
pub struct RawNode {
    pub id: String,
    pub ignored: bool,
    pub role: String,
    pub name: String,
    pub value: String,
    pub props: Vec<(String, String)>,
    pub children: Vec<String>,
    pub backend: i64,
    pub frame: String,
    /// Backend node id of the `<iframe>` that owns this node's frame (0 = top).
    pub owner: i64,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct SnapNode {
    pub r#ref: String,
    pub role: String,
    pub name: String,
    pub depth: usize,
    pub value: String,
    pub disabled: bool,
    pub focused: bool,
    pub checked: String,
    pub hidden: bool,
    pub backend: i64,
}

fn ax_str(v: &Value) -> String {
    match &v["value"] {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// Parse `Accessibility.getFullAXTree` output for one frame.
pub fn parse(result: &Value, frame: &str, owner: i64) -> Vec<RawNode> {
    let Some(nodes) = result["nodes"].as_array() else {
        return vec![];
    };
    nodes
        .iter()
        .map(|n| RawNode {
            id: n["nodeId"].as_str().unwrap_or("").to_owned(),
            ignored: n["ignored"].as_bool().unwrap_or(false),
            role: ax_str(&n["role"]),
            name: ax_str(&n["name"]),
            value: ax_str(&n["value"]),
            props: n["properties"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .map(|p| {
                            (
                                p["name"].as_str().unwrap_or("").to_owned(),
                                ax_str(&p["value"]),
                            )
                        })
                        .collect()
                })
                .unwrap_or_default(),
            children: n["childIds"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|c| c.as_str().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default(),
            backend: n["backendDOMNodeId"].as_i64().unwrap_or(0),
            frame: frame.to_owned(),
            owner,
        })
        .collect()
}

fn prop<'a>(n: &'a RawNode, name: &str) -> Option<&'a str> {
    n.props
        .iter()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.as_str())
}

fn normalize_mask(v: &str) -> String {
    let t = v.trim();
    if !t.is_empty() && t.chars().all(|c| c == '\u{2022}') {
        MASKED.to_owned()
    } else {
        v.to_owned()
    }
}

fn skippable(n: &RawNode) -> bool {
    n.ignored
        || matches!(n.role.as_str(), "none" | "generic" | "InlineTextBox")
        || (n.role == "StaticText" && n.name.is_empty())
}

enum Step<'a> {
    Visit(&'a str, usize),
    FrameRoot(&'a str, usize),
}

pub fn build(nodes: &[RawNode], interactive: bool) -> Vec<SnapNode> {
    let mut by_id: HashMap<&str, &RawNode> = HashMap::with_capacity(nodes.len());
    let mut parent: HashMap<&str, &str> = HashMap::new();
    let mut children: HashMap<&str, Vec<&str>> = HashMap::with_capacity(nodes.len());
    let mut backend_to_ax: HashMap<i64, &str> = HashMap::new();
    let mut frame_order: Vec<&str> = vec![];
    let mut frame_owner: HashMap<&str, i64> = HashMap::new();
    for n in nodes {
        by_id.insert(&n.id, n);
        children
            .entry(&n.id)
            .or_default()
            .extend(n.children.iter().map(String::as_str));
        if n.backend != 0 {
            backend_to_ax.insert(n.backend, &n.id);
        }
        if !frame_order.contains(&n.frame.as_str()) {
            frame_order.push(&n.frame);
        }
        if n.owner != 0 {
            frame_owner.entry(&n.frame).or_insert(n.owner);
        }
        for c in &n.children {
            parent.insert(c, &n.id);
        }
    }

    // Hidden is inherited: a child of a hidden node is hidden too.
    let hidden: HashSet<&str> = nodes
        .iter()
        .filter(|n| prop(n, "hidden") == Some("true"))
        .map(|n| n.id.as_str())
        .collect();
    let max_walk = parent.len() + 1;
    let is_hidden = |id: &str| {
        let mut cur = id;
        for _ in 0..max_walk {
            if hidden.contains(cur) {
                return true;
            }
            match parent.get(cur) {
                Some(p) => cur = p,
                None => break,
            }
        }
        false
    };

    let mut frame_roots: HashMap<&str, Vec<&str>> = HashMap::new();
    for n in nodes {
        let is_root = match parent.get(n.id.as_str()).and_then(|p| by_id.get(p)) {
            Some(p) => p.frame != n.frame,
            None => true,
        };
        if is_root {
            frame_roots.entry(&n.frame).or_default().push(&n.id);
        }
    }
    let root_frame = frame_order
        .iter()
        .find(|f| frame_owner.get(*f).copied().unwrap_or(0) == 0)
        .or(frame_order.first())
        .copied()
        .unwrap_or("");

    let mut top: Vec<&str> = vec![];
    let mut frame_children: HashMap<&str, Vec<&str>> = HashMap::new();
    for f in &frame_order {
        let Some(roots) = frame_roots.get(f) else {
            continue;
        };
        let owner_ax = frame_owner
            .get(f)
            .and_then(|b| backend_to_ax.get(b))
            .copied();
        match owner_ax {
            Some(ax) if *f != root_frame => frame_children.entry(ax).or_default().extend(roots),
            _ => top.extend(roots),
        }
    }
    if top.is_empty() {
        top = nodes.iter().map(|n| n.id.as_str()).collect();
    }

    let mut out = vec![];
    let mut visited: HashSet<&str> = HashSet::new();
    let mut stack: Vec<Step> = top.iter().rev().map(|id| Step::Visit(id, 0)).collect();
    while let Some(step) = stack.pop() {
        match step {
            Step::FrameRoot(id, depth) => {
                let Some(n) = by_id.get(id) else { continue };
                if n.owner != 0 && matches!(n.role.as_str(), "WebArea" | "RootWebArea") {
                    for c in children.get(id).into_iter().flatten().rev() {
                        stack.push(Step::Visit(c, depth));
                    }
                } else {
                    stack.push(Step::Visit(id, depth));
                }
            }
            Step::Visit(id, depth) => {
                if id.is_empty() || !visited.insert(id) {
                    continue;
                }
                let Some(n) = by_id.get(id) else { continue };
                let keep = !skippable(n)
                    && (!interactive
                        || INTERACTIVE.contains(&n.role.as_str())
                        || CONTEXT.contains(&n.role.as_str()));
                if keep {
                    let mut e = SnapNode {
                        r#ref: format!("e{}", out.len()),
                        role: n.role.clone(),
                        name: n.name.clone(),
                        depth,
                        value: normalize_mask(&n.value),
                        backend: n.backend,
                        hidden: is_hidden(id),
                        ..Default::default()
                    };
                    for (k, v) in &n.props {
                        match k.as_str() {
                            "disabled" if v == "true" => e.disabled = true,
                            "focused" if v == "true" => e.focused = true,
                            "checked" if matches!(v.as_str(), "true" | "false" | "mixed") => {
                                e.checked = v.clone()
                            }
                            "autocomplete"
                                if matches!(
                                    v.trim().to_ascii_lowercase().as_str(),
                                    "current-password" | "new-password"
                                ) =>
                            {
                                e.value = MASKED.into()
                            }
                            _ => {}
                        }
                    }
                    out.push(e);
                }
                for f in frame_children.get(id).into_iter().flatten().rev() {
                    stack.push(Step::FrameRoot(f, depth + 1));
                }
                for c in children.get(id).into_iter().flatten().rev() {
                    stack.push(Step::Visit(c, depth + 1));
                }
            }
        }
    }
    out
}

fn clip(s: &str, max: usize) -> String {
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if s.chars().count() <= max {
        s
    } else {
        s.chars().take(max).collect::<String>() + "…"
    }
}

/// Compact text form for the model: `  e12 button "Send" [disabled]`.
pub fn render(nodes: &[SnapNode]) -> String {
    let base = nodes.iter().map(|n| n.depth).min().unwrap_or(0);
    let mut s = String::new();
    for n in nodes {
        let indent = (n.depth - base).min(12);
        s.push_str(&"  ".repeat(indent));
        s.push_str(&n.r#ref);
        s.push(' ');
        s.push_str(&n.role);
        if !n.name.is_empty() {
            s.push_str(&format!(" \"{}\"", clip(&n.name, 120)));
        }
        if !n.value.is_empty() {
            s.push_str(&format!(" value=\"{}\"", clip(&n.value, 80)));
        }
        if !n.checked.is_empty() {
            s.push_str(&format!(" checked={}", n.checked));
        }
        for (flag, label) in [
            (n.disabled, "disabled"),
            (n.focused, "focused"),
            (n.hidden, "hidden"),
        ] {
            if flag {
                s.push_str(&format!(" [{label}]"));
            }
        }
        s.push('\n');
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(id: &str, role: &str, name: &str, children: &[&str], backend: i64) -> RawNode {
        RawNode {
            id: id.into(),
            role: role.into(),
            name: name.into(),
            children: children.iter().map(|c| c.to_string()).collect(),
            backend,
            frame: "F".into(),
            ..Default::default()
        }
    }

    #[test]
    fn refs_follow_tree_order_and_filters_apply() {
        let mut pw = node("5", "textbox", "Password", &[], 15);
        pw.value = "hunter2".into();
        pw.props
            .push(("autocomplete".into(), "current-password".into()));
        let mut hidden_menu = node("6", "generic", "", &["7"], 16);
        hidden_menu.props.push(("hidden".into(), "true".into()));
        let nodes = vec![
            node("1", "RootWebArea", "Shop", &["2", "3", "4", "5", "6"], 11),
            node("2", "heading", "Welcome", &["8"], 12),
            node("3", "paragraph", "Some text", &[], 13),
            node("4", "button", "Buy", &[], 14),
            pw,
            hidden_menu,
            node("7", "link", "Secret", &[], 17),
            node("8", "StaticText", "", &[], 0),
        ];
        let all = build(&nodes, false);
        assert_eq!(
            all.iter().map(|n| n.r#ref.as_str()).collect::<Vec<_>>(),
            ["e0", "e1", "e2", "e3", "e4", "e5"]
        );
        let small = build(&nodes, true);
        let names: Vec<_> = small
            .iter()
            .map(|n| (n.role.as_str(), n.name.as_str()))
            .collect();
        assert_eq!(
            names,
            [
                ("heading", "Welcome"),
                ("button", "Buy"),
                ("textbox", "Password"),
                ("link", "Secret")
            ]
        );
        assert_eq!(small[1].backend, 14, "ref maps to the backend node");
        assert_eq!(small[2].value, MASKED, "passwords never appear");
        assert!(small[3].hidden, "hidden is inherited from the parent");
        let text = render(&small);
        assert!(text.contains("e1 button \"Buy\""), "{text}");
        assert!(text.contains("[hidden]"));
    }

    #[test]
    fn child_frames_nest_under_their_iframe() {
        let mut nodes = vec![
            node("1", "RootWebArea", "Top", &["2", "3"], 1),
            node("2", "Iframe", "", &[], 50),
            node("3", "button", "After", &[], 3),
        ];
        let mut inner_root = node("10", "RootWebArea", "Inner", &["11"], 100);
        inner_root.frame = "C".into();
        inner_root.owner = 50;
        let mut inner_btn = node("11", "button", "Pay", &[], 101);
        inner_btn.frame = "C".into();
        inner_btn.owner = 50;
        nodes.insert(0, inner_btn);
        nodes.insert(0, inner_root);
        let out = build(&nodes, true);
        let order: Vec<_> = out.iter().map(|n| n.name.as_str()).collect();
        assert_eq!(
            order,
            ["", "Pay", "After"],
            "frame content follows its iframe"
        );
        assert_eq!(out[1].depth, out[0].depth + 1);
    }

    #[test]
    fn parses_cdp_values() {
        let v = serde_json::json!({ "nodes": [{ "nodeId": "1", "ignored": false, "role": { "type": "role", "value": "slider" },
            "name": { "type": "computedString", "value": "Volume" }, "value": { "type": "number", "value": 7 },
            "properties": [{ "name": "focused", "value": { "type": "boolean", "value": true } }], "childIds": [], "backendDOMNodeId": 9 }] });
        let n = parse(&v, "F", 0);
        assert_eq!(
            (n[0].role.as_str(), n[0].value.as_str(), n[0].backend),
            ("slider", "7", 9)
        );
        assert!(build(&n, true)[0].focused);
    }
}
