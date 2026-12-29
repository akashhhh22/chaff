//! Generic pure-Rust Burkhard-Keller metric tree (`BkTree<K, V>`) (`REQ-DUP-002`).

type MetricFn<K> = Box<dyn Fn(&K, &K) -> u32 + Send + Sync>;

/// Match entry returned by [`BkTree::search_within`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BkMatch<'a, K, V> {
    pub distance: u32,
    pub key: &'a K,
    pub value: &'a V,
}

struct BkNode<K, V> {
    first_key: K,
    first_value: V,
    extra_bucket: Vec<(K, V)>,
    children: Vec<(u32, usize)>,
}

/// Generic pure-Rust BK-Tree supporting arbitrary integer metric `Fn(&K, &K) -> u32`,
/// duplicate-safe distance-`0` buckets, and sub-linear radius lookup (`REQ-DUP-002`).
pub struct BkTree<K, V> {
    metric: MetricFn<K>,
    nodes: Vec<BkNode<K, V>>,
    total_items: usize,
}

impl<K, V> BkTree<K, V> {
    /// Constructs an empty [`BkTree`] governed by `metric` (which must satisfy the triangle inequality).
    pub fn new<F>(metric: F) -> Self
    where
        F: Fn(&K, &K) -> u32 + Send + Sync + 'static,
    {
        Self {
            metric: Box::new(metric),
            nodes: Vec::new(),
            total_items: 0,
        }
    }

    /// Inserts `(key, value)` into the tree. Keys at distance `0` from an existing pivot
    /// append safely to that node's bucket without overwriting prior entries.
    pub fn insert(&mut self, key: K, value: V) {
        if self.nodes.is_empty() {
            self.nodes.push(BkNode {
                first_key: key,
                first_value: value,
                extra_bucket: Vec::new(),
                children: Vec::new(),
            });
            self.total_items = 1;
            return;
        }

        let mut curr_idx = 0usize;
        loop {
            let dist = (self.metric)(&self.nodes[curr_idx].first_key, &key);
            if dist == 0 {
                self.nodes[curr_idx].extra_bucket.push((key, value));
                self.total_items += 1;
                return;
            }

            if let Some(&(_, next_idx)) = self.nodes[curr_idx]
                .children
                .iter()
                .find(|&&(edge_d, _)| edge_d == dist)
            {
                curr_idx = next_idx;
            } else {
                let new_idx = self.nodes.len();
                self.nodes.push(BkNode {
                    first_key: key,
                    first_value: value,
                    extra_bucket: Vec::new(),
                    children: Vec::new(),
                });
                self.nodes[curr_idx].children.push((dist, new_idx));
                self.total_items += 1;
                return;
            }
        }
    }

    /// Finds all entries `(key, value)` within `distance <= max_distance` of `query`.
    pub fn search_within(&self, query: &K, max_distance: u32) -> Vec<BkMatch<'_, K, V>> {
        self.search_within_stats(query, max_distance).0
    }

    /// Performs [`BkTree::search_within`] and also returns the count of visited tree nodes
    /// for verifying sub-linear metric pruning.
    pub fn search_within_stats(
        &self,
        query: &K,
        max_distance: u32,
    ) -> (Vec<BkMatch<'_, K, V>>, usize) {
        let mut matches = Vec::new();
        if self.nodes.is_empty() {
            return (matches, 0);
        }

        let mut visited = 0usize;
        let mut stack = vec![0usize];

        while let Some(node_idx) = stack.pop() {
            visited += 1;
            let node = &self.nodes[node_idx];
            let dist = (self.metric)(query, &node.first_key);

            if dist <= max_distance {
                matches.push(BkMatch {
                    distance: dist,
                    key: &node.first_key,
                    value: &node.first_value,
                });
                for (extra_k, extra_v) in &node.extra_bucket {
                    let extra_dist = (self.metric)(query, extra_k);
                    if extra_dist <= max_distance {
                        matches.push(BkMatch {
                            distance: extra_dist,
                            key: extra_k,
                            value: extra_v,
                        });
                    }
                }
            }

            let min_edge = dist.saturating_sub(max_distance);
            let max_edge = dist.saturating_add(max_distance);
            for &(edge_dist, child_idx) in &node.children {
                if edge_dist >= min_edge && edge_dist <= max_edge {
                    stack.push(child_idx);
                }
            }
        }

        (matches, visited)
    }

    /// Total number of inserted `(key, value)` pairs across all node buckets.
    pub const fn len(&self) -> usize {
        self.total_items
    }

    /// Returns `true` if the tree contains zero items.
    pub const fn is_empty(&self) -> bool {
        self.total_items == 0
    }

    /// Total number of distinct metric pivot nodes in the tree.
    pub fn node_count(&self) -> usize {
        self.nodes.len()
    }
}
