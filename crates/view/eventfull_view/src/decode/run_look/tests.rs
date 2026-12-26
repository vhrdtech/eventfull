//! The card of an item with more fields than are listed.

use eventfull_datagen::bundled;
use shrink_wrap::{ElementSize, UNib32};
use ww_self::{FieldOwned, FieldsOwned, FieldsValueOwned, ItemStructOwned, TypeLocationOwned, ValueOwned};

use super::*;

/// A struct of the fields `f0`, `f1` and so on, `count` of them, each of type `ty`.
fn structure(ident: &str, count: usize, ty: &TypeOwned) -> TypeLocationOwned {
    let field = |k| FieldOwned {
        ident: Some(format!("f{k}")),
        default: None,
        since: None,
        ty: ty.clone(),
        docs: vec![],
        slot: None,
        series_opaque: false,
    };
    let ty = TypeOwned::Struct(ItemStructOwned {
        instance_of: None,
        size: ElementSize::Unsized,
        crate_idx: UNib32(0),
        docs: vec![],
        ident: ident.to_owned(),
        path: None,
        generics: vec![],
        fields: FieldsOwned::Named((0..count).map(field).collect()),
        sparse: false,
        extra: None,
    });
    TypeLocationOwned::InLine { ty, crate_idx: UNib32(0) }
}

fn values(count: usize, value: &ValueOwned) -> ValueOwned {
    ValueOwned::Struct {
        fields: FieldsValueOwned::Named((0..count).map(|k| (format!("f{k}"), value.clone())).collect()),
    }
}

/// The rows of the card of an item of 30 flags in each of `groups` groups, by a look without rows.
fn rows(groups: usize) -> Vec<(String, String)> {
    let mut bundle = ww_self::snapshot::decode(&bundled::bundle()).expect("a bundle");
    let first = u32::try_from(bundle.types.len()).expect("few types");
    let nth = |k: u32| TypeOwned::OutOfLine { type_idx: UNib32(first + k) };
    bundle.types.push(structure("Group", 30, &TypeOwned::Bool));
    bundle.types.push(structure("Groups", groups, &nth(0)));
    let value = values(groups, &values(30, &ValueOwned::Bool(true)));
    let payload = value.ser_shrink_wrap_dyn(&nth(1), &bundle).expect("encodes");
    let decoder = LookDecoder::new(Arc::new(bundle), nth(1), "Groups", LookOwned::line("x")).expect("a look of the type");
    let mut tip = Tooltip::default();
    tip.item(0);
    decoder.tooltip(&payload, 0, 3, &mut tip);
    let item = tip.items().next().expect("one item");
    item.lines().map(|(name, text)| (name.to_owned(), text.to_owned())).collect()
}

#[test]
fn a_card_counts_every_field_it_leaves_out() {
    let last = |rows: &[(String, String)]| rows.last().cloned().expect("rows");
    let left = |count: usize| ("..".to_owned(), format!("{count} more fields"));
    let few = rows(8);
    assert_eq!((few.len(), last(&few).0.as_str()), (240, "f7.f29"), "all are there");
    let many = rows(10);
    assert_eq!((many.len(), last(&many)), (ROWS_MAX + 1, left(300 - ROWS_MAX)));
    let most = rows(40);
    assert_eq!((most.len(), last(&most)), (ROWS_MAX + 1, left(1200 - ROWS_MAX)), "past what the look lists too");
}
