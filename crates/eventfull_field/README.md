# eventfull_field

A numeric field of a track's items read by its path, through the API bundle of their type, and a filter on it: what the producers over events tracks share.

- `Filter`: the field's path and the range it passes in, part of a producer's settings.
- `Field`: the filter over one track's items. Their type decodes from the bundle the run holds, or `eventfull_core`'s own; definitions the bundle leaves out (`exact_units`' `Fixed`) come from the caller's snapshot resolver (`ww_snapshots::Resolver`).
