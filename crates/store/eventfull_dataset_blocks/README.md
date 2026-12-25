# eventfull_dataset_blocks

Tables of `eventfull_dataset` as steps and readers send them (`eventfull_table_api`), and back.

- `sent_columns`, `sent_input_columns`, `sent_conditions`: what a table is, for a request.
- `SentRows`: the rows of a table a part at a time, as cells of a block.
- `columns`, `conditions`, `values`: what came, as a table has it.
- `TableBuilder`: a table in memory made of the blocks that come.

Ticks of a clock have no place in those contracts: a column of times is refused with its name.
