# Compiled corpus observations

[The shard harness](../compiled_corpus.rs) freezes the fixture and its privileged setup, emits all body entries and checks the linked program against its independently compiled interpreter reference.

[values.rs](values.rs) records ordered result values. Raw table traversal preserves cell identity, aliases, cycles and iteration order without calling guest metamethods.

[edge.rs](edge.rs) exercises host and legacy bytecode operations that lack pinned source-corpus witnesses. Every unfiltered shard zero checks the prescribed image, both VMs’ actual opcode counts and strict rejection of an interpreted child and an omitted uncalled child before printing the control receipt. The runtime linker reuses the control program and compares the interpreted and generated opcode witnesses. These controls are reported separately from both oracle denominators.

The runtime linker harness in [compiled_corpus.rs](../compiled_corpus.rs) uses the same fixture setup and comparisons. It requires native runtime evidence per executed frozen body and rejects changes to the original bytecode.
