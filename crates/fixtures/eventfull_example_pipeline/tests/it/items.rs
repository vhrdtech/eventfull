//! The item types as the definitions name them.

use eventfull_example_pipeline::{Above, Burst, NamedOwned, Pause, Pulse};
use eventfull_look::find_stored;
use eventfull_pipeline::Item;

#[test]
fn the_definitions_have_each_type_under_its_name() {
    for ty in [Pulse::ty(), Burst::ty(), Pause::ty(), Above::ty(), NamedOwned::ty()] {
        let named = ty.reference();
        let bundle = ww_self::snapshot::decode(ty.bundle).expect("the definitions read");
        // the crate exports the types of its private modules again
        assert_eq!(named.path, ty.name);
        assert!(find_stored(&bundle, &named.krate, &named.path).is_some(), "{} is not defined", named.path);
    }
}
