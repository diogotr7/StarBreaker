//! The groups that need no graph, from `data/fixed_groups.json`: [`build`].

use serde_json::Value;
use starbreaker_blend::node_tree::{NodeGroup, NODE_DO_OUTPUT};
use starbreaker_blend::{IdPropValue, PtrAlloc};

use crate::data::{fixed_groups, interface_socket, spec};

const INPUT_ITEM: i32 = 1;

/// The fixed group `name`. The data is a part of the program, so an error in it is a bug.
pub fn build(ptrs: &mut PtrAlloc, name: &str) -> NodeGroup {
    let stored = fixed_groups().groups.get(name).unwrap_or_else(|| panic!("{name} is not in fixed_groups.json"));
    let (inputs, outputs): (Vec<_>, Vec<_>) = stored.interface.iter().partition(|item| item.flag == INPUT_ITEM);
    let sockets = |items: Vec<_>| items.into_iter().map(interface_socket).collect();
    let mut group = NodeGroup::with_sockets(ptrs, name, sockets(inputs), sockets(outputs));
    let tree = &mut group.tree;
    let mut index = rustc_hash::FxHashMap::default();
    for (node_name, stored) in &stored.nodes {
        assert!(stored.group.is_none(), "{name}: node {node_name} uses another group, which is not written yet");
        let node = tree.add(ptrs, spec(node_name, &stored.idname, stored.width, &stored.node), stored.location);
        index.insert(&**node_name, node);
        let node = tree.node_mut(node);
        node.label.clone_from(&stored.label);
        (node.custom1, node.custom2, node.custom3, node.custom4) = stored.node.custom;
        if stored.settings.get("is_active_output") == Some(&Value::Bool(true)) {
            node.flag |= NODE_DO_OUTPUT;
        }
    }
    for [from, output, to, input] in &stored.links {
        let link = tree.output(index[&**from], output).and_then(|from| Ok((from, tree.input(index[&**to], input)?)));
        let (from, to) = link.unwrap_or_else(|error| panic!("fixed_groups.json, {name}: {error}"));
        tree.link(ptrs, from, to);
    }
    let properties = stored.properties.iter().map(|(key, value)| (key.clone(), property(name, value))).collect();
    group.set_properties(ptrs, properties);
    group
}

fn property(group: &str, value: &Value) -> IdPropValue {
    match value {
        Value::String(text) => IdPropValue::String(text.clone()),
        Value::Bool(value) => IdPropValue::Bool(*value),
        value => match value.as_i64().and_then(|v| i32::try_from(v).ok()) {
            Some(value) => IdPropValue::Int(value),
            None => panic!("fixed_groups.json, {group}: property {value}"),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every group of the dump that has only sockets that the writer knows.
    #[test]
    fn the_surface_groups_are_written() {
        let mut ptrs = PtrAlloc::new(0x1000);
        for (name, stored) in &fixed_groups().groups {
            if !name.starts_with("SB To Principled ") && !name.starts_with("StarBreaker Runtime ") {
                continue;
            }
            let group = build(&mut ptrs, name);
            assert_eq!(group.tree.nodes().len(), stored.nodes.len(), "{name}");
            assert!(group.tree.nodes().iter().all(|node| stored.nodes.contains_key(node.name())), "{name}");
            assert_eq!(group.tree.links().count(), stored.links.len(), "{name}");
            group.write(&mut Vec::new()).unwrap_or_else(|error| panic!("{name}: {error}"));
        }
    }

    /// A discarded pixel is not drawn, so a surface group that does not read `Discard` shows what the game cuts away.
    #[test]
    fn every_surface_group_reads_the_discard_value() {
        for (name, stored) in fixed_groups().groups.iter().filter(|(name, _)| name.starts_with("SB To Principled ")) {
            let discard = stored.interface.iter().find(|item| item.name == "Discard").expect("each has the input");
            let read = stored.links.iter().any(|[from, output, ..]| from == "Group Input" && *output == discard.identifier);
            assert!(read, "{name}");
        }
    }
}
