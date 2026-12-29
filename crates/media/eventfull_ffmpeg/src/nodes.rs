//! Which graphics chip decodes a stream: the chips of this PC in the order they are tried, and what was seen of each.
//!
//! A PC may hold several chips, and the first one FFmpeg finds may not know the stream's codec: an old NVIDIA chip
//! under nouveau lies before the Intel one that decodes. FFmpeg then decodes on the CPU without a word. So a stream
//! has a [`Route`]: every chip, then the fallback. A chip that refuses the stream is passed over, for this stream and
//! for later ones of the same codec and profile as large or larger. A chip that fails midway goes behind the others.

use std::collections::VecDeque;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use eventfull_picture::HwDecode;
use ffmpeg_next::codec;

use crate::video::VideoOptions;

/// Where Linux lists the graphics chips.
const DEVICES: &str = "/dev/dri";
/// How a chip that computes without a screen is named there, before its number.
const RENDER_NODE: &str = "renderD";
/// Chips tried at most: as many as FFmpeg looks at.
const NODES_MAX: usize = 8;
/// What is remembered at most, a chip with a codec's profile each; the oldest goes first.
const SEEN_MAX: usize = 256;

/// A graphics chip as Linux numbers it: `/dev/dri/renderD128`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RenderNode(u32);

impl RenderNode {
    /// The node a path such as `/dev/dri/renderD129` names; `None` where its last part is no render node's name.
    pub fn from_path(path: &Path) -> Option<Self> {
        let number = path.file_name()?.to_str()?.strip_prefix(RENDER_NODE)?;
        // a sign or an empty number names no device
        if !number.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        number.parse().ok().map(Self)
    }

    /// Its device file.
    pub fn path(self) -> PathBuf {
        Path::new(DEVICES).join(format!("{RENDER_NODE}{}", self.0))
    }
}

impl fmt::Display for RenderNode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{DEVICES}/{RENDER_NODE}{}", self.0)
    }
}

/// Which graphics chip decodes over VA-API; CUDA and the CPU take no notice of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum NodeChoice {
    /// Any that decodes the stream, tried in the order of their numbers.
    #[default]
    Any,
    /// Any that decodes the stream, this one first: the one that draws, so that no picture crosses between two.
    First(RenderNode),
    /// This one alone.
    Only(RenderNode),
}

/// Who decodes a video.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DecodedBy {
    /// The kind of device, or the CPU.
    pub device: HwDecode,
    /// The graphics chip; `None` on the CPU, and where FFmpeg chose the device by itself.
    pub node: Option<RenderNode>,
}

/// Tells who decodes a reader's video while a player has the reader; its clones tell the same.
#[derive(Debug, Clone, Default)]
pub struct DecodeWatch(Arc<Mutex<Option<DecodedBy>>>);

impl DecodeWatch {
    /// Who gave the last frame; `None` before the first one.
    pub fn get(&self) -> Option<DecodedBy> {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn set(&self, by: DecodedBy) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(by);
    }
}

/// The graphics chips of this PC, in the order of their numbers; none where the system lists none.
pub(crate) fn render_nodes() -> Vec<RenderNode> {
    let entries = std::fs::read_dir(DEVICES).into_iter().flatten().flatten();
    let mut nodes: Vec<RenderNode> = entries.filter_map(|entry| RenderNode::from_path(&entry.path())).collect();
    nodes.sort_unstable();
    nodes.truncate(NODES_MAX);
    nodes
}

/// What is decoded, as far as a chip may take it or not.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Coded {
    pub(crate) codec: codec::Id,
    /// FFmpeg's number; `None` where unknown: nothing is remembered then.
    pub(crate) profile: Option<i32>,
    pub(crate) area: Area,
}

/// A picture's pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Area(pub(crate) u64);

/// What was seen of a chip with one profile of a codec.
#[derive(Debug, Clone, Copy)]
struct Seen {
    node: RenderNode,
    codec: codec::Id,
    profile: i32,
    /// The largest picture it decoded.
    decoded: Option<Area>,
    /// The smallest picture it refused.
    refused: Option<Area>,
    /// How often it failed in between.
    failures: u32,
}

/// What was seen of this PC's chips since the process started.
#[derive(Debug, Default)]
pub(crate) struct Memory(Vec<Seen>);

/// The one memory of the process: what a chip decodes is a fact of the PC, the same for every reader.
// spirit-level: allow(static-interior-mutability) a fact of the PC; readers are opened apart and share no other owner
pub(crate) static MEMORY: Mutex<Memory> = Mutex::new(Memory(Vec::new()));

impl Memory {
    fn of(&self, node: RenderNode, coded: Coded) -> Option<&Seen> {
        self.0.iter().find(|s| s.node == node && s.codec == coded.codec && Some(s.profile) == coded.profile)
    }

    fn change(&mut self, node: RenderNode, coded: Coded, change: impl FnOnce(&mut Seen)) {
        let Some(profile) = coded.profile else {
            return;
        };
        let known = self.0.iter_mut().find(|s| s.node == node && s.codec == coded.codec && s.profile == profile);
        if let Some(seen) = known {
            change(seen);
            return;
        }
        if self.0.len() == SEEN_MAX {
            self.0.remove(0);
        }
        let mut seen = Seen {
            node,
            codec: coded.codec,
            profile,
            decoded: None,
            refused: None,
            failures: 0,
        };
        change(&mut seen);
        self.0.push(seen);
    }

    fn decoded(&mut self, node: RenderNode, coded: Coded) {
        self.change(node, coded, |seen| {
            seen.decoded = seen.decoded.max(Some(coded.area));
            seen.refused = seen.refused.filter(|refused| *refused > coded.area);
        });
    }

    /// A chip that decoded as large a picture before was only busy: it is not written off.
    fn refused(&mut self, node: RenderNode, coded: Coded) {
        self.change(node, coded, |seen| {
            if seen.decoded >= Some(coded.area) {
                seen.failures = seen.failures.saturating_add(1);
            } else {
                seen.refused = Some(seen.refused.map_or(coded.area, |refused| refused.min(coded.area)));
            }
        });
    }

    fn failed(&mut self, node: RenderNode, coded: Coded) {
        self.change(node, coded, |seen| seen.failures = seen.failures.saturating_add(1));
    }

    fn refuses(&self, node: RenderNode, coded: Coded) -> bool {
        self.of(node, coded).and_then(|seen| seen.refused).is_some_and(|refused| refused <= coded.area)
    }

    /// The chips of `nodes` that may decode `coded`: those that failed least first, then `first`, then by number.
    fn order(&self, nodes: &[RenderNode], first: Option<RenderNode>, coded: Coded) -> Vec<RenderNode> {
        let mut nodes: Vec<RenderNode> = nodes.iter().copied().chain(first).filter(|node| !self.refuses(*node, coded)).collect();
        nodes.sort_unstable();
        nodes.dedup();
        nodes.sort_by_key(|node| (self.of(*node, coded).map_or(0, |seen| seen.failures), Some(*node) != first));
        nodes
    }
}

/// The places a stream may be decoded at, the next one first, and the one it is decoded at.
#[derive(Debug)]
pub(crate) struct Route {
    memory: &'static Mutex<Memory>,
    coded: Coded,
    left: VecDeque<DecodedBy>,
    at: DecodedBy,
}

impl Route {
    /// The places for a stream of `coded` as `options` say, on a PC with the chips `nodes`.
    pub(crate) fn plan(memory: &'static Mutex<Memory>, nodes: &[RenderNode], coded: Coded, options: VideoOptions) -> Self {
        let mut left = VecDeque::new();
        let fallback = (options.fallback != options.device).then_some(options.fallback);
        for device in [Some(options.device), fallback].into_iter().flatten() {
            let default = DecodedBy { device, node: None };
            if device != HwDecode::Vaapi {
                left.push_back(default);
                continue;
            }
            let first = match options.node {
                NodeChoice::Any => None,
                NodeChoice::First(node) => Some(node),
                NodeChoice::Only(node) => {
                    left.push_back(DecodedBy { device, node: Some(node) });
                    continue;
                }
            };
            let held = memory.lock().unwrap_or_else(PoisonError::into_inner);
            let tried = held.order(nodes, first, coded);
            let refuses = nodes.iter().any(|node| held.refuses(*node, coded));
            drop(held);
            left.extend(tried.into_iter().map(|node| DecodedBy { device, node: Some(node) }));
            // FFmpeg's own way to a device, for a system that lists no chip or none that opens
            if !refuses {
                left.push_back(default);
            }
        }
        Self {
            memory,
            coded,
            left,
            at: DecodedBy { device: HwDecode::Software, node: None },
        }
    }

    /// The next place, which is where the stream is decoded from now on; `None` where none is left.
    pub(crate) fn advance(&mut self) -> Option<DecodedBy> {
        self.at = self.left.pop_front()?;
        Some(self.at)
    }

    /// The place advanced to has opened.
    pub(crate) fn opened(&mut self) {
        if self.at.node.is_some() {
            // FFmpeg's own way would only find one of the chips again
            self.left.retain(|place| place.node.is_some() || place.device != self.at.device);
        }
    }

    /// Where the stream is decoded.
    pub(crate) fn at(&self) -> DecodedBy {
        self.at
    }

    /// Whether there is another place.
    pub(crate) fn has_next(&self) -> bool {
        !self.left.is_empty()
    }

    fn note(&self, note: impl FnOnce(&mut Memory, RenderNode, Coded)) {
        if let Some(node) = self.at.node {
            note(&mut self.memory.lock().unwrap_or_else(PoisonError::into_inner), node, self.coded);
        }
    }

    /// The place gave a frame.
    pub(crate) fn decoded(&self) {
        self.note(Memory::decoded);
    }

    /// The place does not take the stream.
    pub(crate) fn refused(&self) {
        self.note(Memory::refused);
    }

    /// The place failed at the stream, which it may take another time.
    pub(crate) fn failed(&self) {
        self.note(Memory::failed);
    }

    /// Puts the place behind the other chips, to be tried again after them: whether there is another chip.
    pub(crate) fn put_last(&mut self) -> bool {
        let chips = self.left.iter().take_while(|place| place.device == self.at.device).count();
        if self.at.node.is_none() || chips == 0 {
            return false;
        }
        self.left.insert(chips, self.at);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::video::DecodeThreads;

    const FIRST: RenderNode = RenderNode(128);
    const SECOND: RenderNode = RenderNode(129);
    const BOTH: [RenderNode; 2] = [FIRST, SECOND];
    const MAIN: Coded = Coded { codec: codec::Id::H264, profile: Some(77), area: Area(720 * 576) };
    const HD: Coded = Coded { area: Area(1920 * 1080), ..MAIN };
    const CPU: DecodedBy = DecodedBy { device: HwDecode::Software, node: None };

    fn chip(node: RenderNode) -> DecodedBy {
        DecodedBy { device: HwDecode::Vaapi, node: Some(node) }
    }

    fn options(node: NodeChoice) -> VideoOptions {
        VideoOptions {
            device: HwDecode::Vaapi,
            fallback: HwDecode::Software,
            threads: DecodeThreads::ONE,
            node,
        }
    }

    fn memory() -> &'static Mutex<Memory> {
        Box::leak(Box::default())
    }

    /// Decodes `coded` on a PC whose chips `takes` it: where, and the places tried before.
    fn decode(
        memory: &'static Mutex<Memory>,
        coded: Coded,
        node: NodeChoice,
        takes: impl Fn(RenderNode) -> bool,
    ) -> (DecodedBy, Vec<DecodedBy>) {
        let mut route = Route::plan(memory, &BOTH, coded, options(node));
        let mut refused = Vec::new();
        while let Some(place) = route.advance() {
            route.opened();
            if place.node.is_none_or(&takes) {
                route.decoded();
                return (place, refused);
            }
            route.refused();
            refused.push(place);
        }
        panic!("the CPU decodes everything");
    }

    #[test]
    fn the_chip_that_knows_the_profile_decodes_and_is_remembered() {
        let memory = memory();
        let intel = |node| node == SECOND;
        assert_eq!(decode(memory, MAIN, NodeChoice::Any, intel), (chip(SECOND), vec![chip(FIRST)]));
        assert_eq!(decode(memory, MAIN, NodeChoice::Any, intel), (chip(SECOND), vec![]), "the next channel");
        assert_eq!(decode(memory, HD, NodeChoice::Any, intel), (chip(SECOND), vec![]), "a larger one");
        let other = Coded { profile: Some(100), ..MAIN };
        assert_eq!(decode(memory, other, NodeChoice::Any, |_| true), (chip(FIRST), vec![]), "another profile");
    }

    #[test]
    fn without_a_chip_that_decodes_the_cpu_does() {
        let memory = memory();
        assert_eq!(decode(memory, MAIN, NodeChoice::Any, |_| false), (CPU, vec![chip(FIRST), chip(SECOND)]));
        assert_eq!(decode(memory, MAIN, NodeChoice::Any, |_| false), (CPU, vec![]), "none is asked again");
    }

    #[test]
    fn a_named_chip_wins() {
        let memory = memory();
        assert_eq!(decode(memory, MAIN, NodeChoice::Only(SECOND), |_| true), (chip(SECOND), vec![]));
        assert_eq!(decode(memory, MAIN, NodeChoice::Only(FIRST), |node| node == SECOND), (CPU, vec![chip(FIRST)]));
        assert_eq!(
            decode(memory, MAIN, NodeChoice::Only(FIRST), |_| true),
            (chip(FIRST), vec![]),
            "asked again: it was named"
        );
    }

    #[test]
    fn the_chip_that_draws_is_tried_first() {
        let first = NodeChoice::First(SECOND);
        assert_eq!(decode(memory(), MAIN, first, |_| true), (chip(SECOND), vec![]));
        assert_eq!(decode(memory(), MAIN, first, |node| node == FIRST), (chip(FIRST), vec![chip(SECOND)]));
    }

    #[test]
    fn a_picture_too_large_does_not_write_a_chip_off() {
        let memory = memory();
        assert_eq!(decode(memory, HD, NodeChoice::Any, |_| false).0, CPU);
        assert_eq!(decode(memory, MAIN, NodeChoice::Any, |_| true), (chip(FIRST), vec![]), "a smaller one");
        assert_eq!(decode(memory, HD, NodeChoice::Any, |_| true), (CPU, vec![]));
    }

    #[test]
    fn a_chip_that_decoded_before_is_only_busy() {
        let memory = memory();
        assert_eq!(decode(memory, MAIN, NodeChoice::Only(SECOND), |_| true).0, chip(SECOND));
        assert_eq!(decode(memory, MAIN, NodeChoice::Any, |_| false).0, CPU);
        assert_eq!(decode(memory, MAIN, NodeChoice::Any, |_| true), (chip(SECOND), vec![]));
    }

    #[test]
    fn a_chip_that_fails_midway_goes_behind_the_others() {
        let memory = memory();
        let mut route = Route::plan(memory, &BOTH, MAIN, options(NodeChoice::Any));
        assert_eq!(route.advance(), Some(chip(FIRST)));
        route.opened();
        route.failed();
        assert!(route.put_last(), "there is another");
        assert_eq!(route.advance(), Some(chip(SECOND)));
        assert_eq!(route.advance(), Some(chip(FIRST)), "before the CPU");
        assert!(!route.put_last(), "it is the only one left");
        assert_eq!(decode(memory, MAIN, NodeChoice::Any, |_| true), (chip(SECOND), vec![]), "the next channel");
    }

    #[test]
    fn a_system_that_lists_no_chip_leaves_the_choice_to_ffmpeg() {
        let mut route = Route::plan(memory(), &[], MAIN, options(NodeChoice::Any));
        assert_eq!(route.advance(), Some(DecodedBy { device: HwDecode::Vaapi, node: None }));
        assert_eq!(route.advance(), Some(CPU));
        assert_eq!(route.advance(), None);
    }

    #[test]
    fn a_node_is_read_from_its_path() {
        let of = |path: &str| RenderNode::from_path(Path::new(path));
        assert_eq!(of("/dev/dri/renderD129"), Some(SECOND));
        assert_eq!(SECOND.path(), Path::new("/dev/dri/renderD129"));
        assert_eq!(SECOND.to_string(), "/dev/dri/renderD129");
        for other in ["/dev/dri/card1", "/dev/dri/renderD", "/dev/dri/renderD+1", "renderD99999999999", ""] {
            assert_eq!(of(other), None, "{other}");
        }
    }
}
