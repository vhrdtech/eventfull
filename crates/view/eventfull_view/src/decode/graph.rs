//! Which numbers of an item type draw as graphs (TRK-9): one lane for each number a struct holds, found from the type
//! alone, so a field empty in every item so far has its lane too.
//!
//! A number is a numeric or a quantity ([ww_quantity]), in the struct itself, in a struct inside it, in an array of a
//! fixed length up to [ARRAY_GRAPHS_MAX], in a tuple, or in an `Option` of any of these: its lane has a gap where the
//! option is empty. Everything else (text, enums, flags, lists, long arrays) stays in the lane of the items as they are
//! ([GraphFields::rest]). A number that only counts items, an `Index` or a `Seq` of `exact_units`, says nothing as a graph:
//! it is told apart by its type ([GraphFields::counters]) and draws where a lane asks for it.

use ww_self::{ApiBundleOwned, FieldsOwned, Length, TypeOwned};

/// Graphs one track's items open into; the numbers past them are counted in [GraphFields::left_out] and read in the lane
/// of the items as they are.
pub const GRAPH_FIELDS_MAX: usize = 64;
/// Elements of an array that open into a graph each; a longer array stays whole in the lane of the items.
pub const ARRAY_GRAPHS_MAX: usize = 16;
/// Levels of nesting looked through.
const DEPTH_MAX: usize = 6;

/// The numbers of an item type that draw as graphs.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GraphFields {
    /// The path of each, in the order the type declares them, as [Decoder::number](super::Decoder::number) takes it:
    /// `meter.current`, `phases.0`. One empty path for an item that is a number itself.
    pub paths: Vec<String>,
    /// The paths of the numbers that only count items, a graph each where a lane asks for them
    /// ([LaneDef::counters](crate::LaneDef::counters)).
    pub counters: Vec<String>,
    /// Whether the items hold something no graph shows, [Self::counters] aside, so their own lane still says something.
    pub rest: bool,
    /// Numbers past [GRAPH_FIELDS_MAX].
    pub left_out: usize,
}

impl GraphFields {
    /// The numbers of `ty`, a type of `bundle`.
    pub(super) fn of(ty: &TypeOwned, bundle: &ApiBundleOwned) -> Self {
        let mut out = Self::default();
        out.walk((ty, bundle), &mut String::new(), 0);
        out
    }

    /// Whether the item is one number and nothing else: its own lane draws the graph.
    pub fn is_number(&self) -> bool {
        self.paths.iter().chain(&self.counters).any(String::is_empty)
    }

    /// Whether the items hold no number.
    pub fn is_empty(&self) -> bool {
        self.paths.is_empty() && self.counters.is_empty()
    }

    /// The paths that draw: the measured numbers, and after them the counters where `counters` asks for them, so a graph
    /// keeps its place either way.
    pub fn drawn(&self, counters: bool) -> Vec<String> {
        let more = if counters { self.counters.as_slice() } else { &[] };
        self.paths.iter().chain(more).cloned().collect()
    }

    /// Whether the items hold something the graphs of [Self::drawn] leave out.
    pub fn rest_beside(&self, counters: bool) -> bool {
        self.rest || (!counters && !self.counters.is_empty())
    }

    fn walk(&mut self, (ty, bundle): (&TypeOwned, &ApiBundleOwned), path: &mut String, depth: usize) {
        let Ok(ty) = ty.get_in_line(bundle) else {
            self.rest = true;
            return;
        };
        if eventfull_field::is_counter(ty, bundle) {
            self.number(path, true);
            return;
        }
        if is_quantity(ty, bundle) || matches!(ty, TypeOwned::NumericAny(_)) {
            self.number(path, false);
            return;
        }
        if depth >= DEPTH_MAX {
            self.rest = true;
            return;
        }
        match ty {
            TypeOwned::Box(inner) | TypeOwned::Option { some_ty: inner } => self.walk((inner, bundle), path, depth + 1),
            TypeOwned::Struct(s) => match &s.fields {
                FieldsOwned::Named(fields) => {
                    for f in fields.iter().filter(|f| !f.is_flag()) {
                        match f.ident.as_deref() {
                            Some(name) => self.below((&f.ty, bundle), (path, name), depth),
                            None => self.rest = true,
                        }
                    }
                }
                FieldsOwned::Unnamed(fields) => {
                    for (k, f) in fields.iter().filter(|f| !f.is_flag()).enumerate() {
                        self.below((&f.ty, bundle), (path, &k.to_string()), depth);
                    }
                }
                FieldsOwned::Unit => self.rest = true,
            },
            TypeOwned::Tuple(types) => {
                for (k, t) in types.iter().enumerate() {
                    self.below((t, bundle), (path, &k.to_string()), depth);
                }
            }
            TypeOwned::Array { len: Length::Fixed(n), ty } if usize::try_from(n.0).is_ok_and(|n| n <= ARRAY_GRAPHS_MAX) => {
                for k in 0..n.0 {
                    self.below((ty, bundle), (path, &k.to_string()), depth);
                }
            }
            _ => self.rest = true,
        }
    }

    /// Walks the part `name` of the value at `path`.
    fn below(&mut self, of: (&TypeOwned, &ApiBundleOwned), (path, name): (&mut String, &str), depth: usize) {
        let len = path.len();
        if len > 0 {
            path.push('.');
        }
        path.push_str(name);
        self.walk(of, path, depth + 1);
        path.truncate(len);
    }

    fn number(&mut self, path: &str, counts: bool) {
        if self.paths.len() + self.counters.len() < GRAPH_FIELDS_MAX {
            let list = if counts { &mut self.counters } else { &mut self.paths };
            list.push(path.to_owned());
        } else {
            self.left_out += 1;
            self.rest = true;
        }
    }
}

/// Whether `ty`, in line, is a quantity type of `bundle`: a number with a unit, whatever its fields are.
fn is_quantity(ty: &TypeOwned, bundle: &ApiBundleOwned) -> bool {
    matches!(ty, TypeOwned::Struct(_))
        && (ww_quantity::is_quantity(ty, bundle)
            || ww_quantity::is_any_quantity(ty, bundle)
            || ww_quantity::fixed_of(ty, bundle).is_some()
            || ww_quantity::coded_of(ty, bundle).is_some()
            || ww_quantity::point_of(ty, bundle).is_some())
}
