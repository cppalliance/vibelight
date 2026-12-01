//! Tests each detector of containers and access profiles on a small
//! library where it finds its lead, and on a close one where it finds
//! none.

use crate::md::leads::types::tests::{Case, check_cases_with};

/// The imports the cases share.
const USES: &str = "use std::cell::RefCell;\n\
    use std::collections::{BTreeMap, HashMap, HashSet, LinkedList, VecDeque};\n\
    use std::rc::Rc;\n\
    use std::sync::Arc;\n\
    pub struct Id(u32);\n\
    pub struct Job;\n";

const CASES: &[Case] = &[
    Case::new(
        "container-smell",
        "pub struct A { pub queue: LinkedList<u8>, pub names: Vec<(String, Job)>,\n\
         pub nested: HashMap<String, BTreeMap<u8, u8>>, pub shared: Rc<RefCell<Job>> }\n",
        &["A::names", "A::nested", "A::queue", "A::shared"],
        "pub struct A { pub queue: VecDeque<u8>, pub spans: Vec<(usize, usize)>,\n\
         pub nested: HashMap<String, Vec<u8>>, pub shared: Rc<Job>, pub cell: RefCell<Job> }\n",
    ),
    Case::new(
        "parallel-collections",
        "pub struct Table { pub jobs: HashMap<Id, Job>, pub done: Vec<Id>, pub held: HashSet<Id> }\n",
        &["Table::done, Table::held, Table::jobs"],
        "pub struct Lists { pub pending: Vec<Job>, pub done: Vec<Job>,\n\
         pub names: HashMap<String, u8>, pub ages: HashMap<String, u32> }\n\
         pub enum Phase {\n\
         Active { jobs: HashMap<Id, Job>, held: HashSet<Id> },\n\
         Idle { done: Vec<Id> },\n\
         }\n",
    ),
    Case::new(
        "shared-key",
        "pub struct Table { jobs: HashMap<Id, Job> }\npub struct Queue { ready: VecDeque<Id> }\n\
         pub struct Engine { table: Table, queue: Queue }\npub struct Outer { engine: Box<Engine> }\n",
        &["Outer, Queue::ready, Table::jobs"],
        "pub struct Table { jobs: HashMap<Id, Job> }\npub struct Queue { ready: VecDeque<Id> }\n\
         pub struct Engine { table: Table, queue: Arc<Queue> }\npub struct Outer { engine: Box<Engine> }\n",
    ),
    Case::new(
        "linear-search",
        "pub struct Item { pub id: u32 }\npub struct Store { items: Vec<Item> }\n\
         impl Store {\n\
         pub fn has(&self, id: u32) -> bool { self.items.iter().any(|i| i.id == id) }\n\
         pub fn get(&self, id: u32) -> Option<&Item> { self.items.iter().find(|i| i.id == id) }\n\
         pub fn count(&self, wanted: &[u32], all: &[u32]) -> usize {\n\
         let mut n = 0; for t in all { if wanted.contains(t) { n += 1; } } n }\n\
         }\n",
        &["Store::count", "Store::get, Store::has, Store::items"],
        "pub struct Item { pub id: u32 }\npub struct Store { items: Vec<Item> }\n\
         impl Store {\n\
         pub fn has(&self, id: u32) -> bool { self.items.iter().any(|i| i.id == id) }\n\
         pub fn known(&self, wanted: &[u32], t: u32) -> bool { wanted.contains(&t) }\n\
         }\n",
    ),
    Case::new(
        "front-ops-on-vec",
        "pub struct Queue { items: Vec<u8> }\n\
         impl Queue {\n\
         pub fn pop(&mut self) -> u8 { self.items.remove(0) }\n\
         pub fn shift(&mut self, x: u8) { self.items.insert(0, x); }\n\
         }\n\
         pub fn first(v: &mut Vec<u8>) -> u8 { v.remove(0) }\n",
        &[
            "first",
            "Queue::items, Queue::pop",
            "Queue::items, Queue::shift",
        ],
        "pub struct Queue { items: VecDeque<u8>, list: Vec<u8> }\n\
         impl Queue {\n\
         pub fn pop(&mut self) -> Option<u8> { self.items.remove(0) }\n\
         pub fn second(&mut self) -> u8 { self.list.remove(1) }\n\
         }\n",
    ),
    Case::new(
        "sort-after-push",
        "pub struct Board { scores: Vec<u32> }\n\
         impl Board { pub fn add(&mut self, s: u32) { self.scores.push(s); self.scores.sort(); } }\n",
        &["Board::add, Board::scores"],
        "pub struct Board { scores: Vec<u32> }\n\
         impl Board { pub fn fill(&mut self, all: &[u32]) {\n\
         for &s in all { self.scores.push(s); } self.scores.sort(); } }\n",
    ),
    Case::new(
        "sorted-unordered-map",
        "pub struct Index { map: HashMap<String, u32> }\n\
         impl Index {\n\
         pub fn names(&self) -> Vec<&String> { self.map.keys().sorted().collect() }\n\
         pub fn by_val(&self) { self.map.values().collect().sort(); }\n\
         }\n",
        &["Index::by_val, Index::map", "Index::map, Index::names"],
        "pub struct Index { map: HashMap<String, u32>, tree: BTreeMap<String, u32> }\n\
         impl Index {\n\
         pub fn names(&self) -> Vec<&String> { self.map.keys().collect() }\n\
         pub fn ordered(&self) -> Vec<&String> { self.tree.keys().sorted().collect() }\n\
         pub fn sorted_tree(&self) { self.tree.values().collect().sort(); }\n\
         }\n",
    ),
    Case::new(
        "co-mutated",
        "pub struct Reg { names: HashMap<u32, String>, ages: HashMap<u32, u8>, log: Vec<u32> }\n\
         impl Reg {\n\
         pub fn add(&mut self, id: u32, name: String, age: u8) {\n\
         self.names.insert(id, name); self.ages.insert(id, age); self.log.push(id); }\n\
         pub fn drop_id(&mut self, id: u32) { self.names.remove(&id); self.ages.remove(&id); }\n\
         }\n",
        &["Reg::ages, Reg::names"],
        "pub struct Reg { names: HashMap<u32, String>, ages: HashMap<u32, u8>, log: Vec<u32> }\n\
         impl Reg {\n\
         pub fn add(&mut self, id: u32, name: String, age: u8) {\n\
         self.names.insert(id, name); self.ages.insert(id, age); self.log.push(id); }\n\
         pub fn drop_id(&mut self, id: u32) { self.names.remove(&id); self.ages.remove(&id); }\n\
         pub fn rename(&mut self, id: u32, name: String) { self.names.insert(id, name); }\n\
         }\n",
    ),
];

#[test]
fn container_detectors_find_leads_and_skip_close_cases() {
    check_cases_with(USES, CASES);
}
