//! A readable place for each node: [`arrange`]. It has no effect on the result.

use starbreaker_blend::node_tree::NodeTree;

const COLUMN: f32 = 220.0;
const NODE_GAP: f32 = 40.0;
const HEADER: f32 = 80.0;
const SOCKET: f32 = 22.0;

/// Put each node in the column left of all its users, in columns from right to left.
pub fn arrange(tree: &mut NodeTree) {
    let count = tree.nodes().len();
    let mut sources: Vec<Vec<usize>> = vec![Vec::new(); count];
    let mut open = vec![0; count];
    for ((from, _), (to, _)) in tree.links() {
        sources[to].push(from);
        open[from] += 1;
    }
    let mut column = vec![0; count];
    let mut todo: Vec<usize> = (0..count).filter(|node| open[*node] == 0).collect();
    while let Some(node) = todo.pop() {
        for &source in &sources[node] {
            column[source] = column[source].max(column[node] + 1);
            open[source] -= 1;
            if open[source] == 0 {
                todo.push(source);
            }
        }
    }
    let mut bottom = vec![0.0; column.iter().max().map_or(0, |last| last + 1)];
    for (node, column) in column.into_iter().enumerate() {
        let node = tree.node_mut(node);
        let sockets = node.inputs().len() + node.outputs().len();
        node.location = [-(column as f32) * COLUMN, bottom[column]];
        bottom[column] -= HEADER + SOCKET * sockets as f32 + NODE_GAP;
    }
}
