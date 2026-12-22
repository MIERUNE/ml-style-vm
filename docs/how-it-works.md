# How it works

A map style is a set of rules, such as "hide paths" or "draw primary roads
wider". ml-style-vm applies those rules to map data. For each road, building or
place (a *feature*), it works out whether to show it and how it should look.
Your renderer then does the drawing.

![Five roads and a style go into ml-style-vm. Three roads come out orange with widths 6, 4 and 1, and two paths are hidden.](images/how-it-works/what-it-does.svg)

The figures below keep using these roads and this style.

## What is a bytecode VM?

A **virtual machine** (VM) here is a small program that acts like a very simple
computer. It is unrelated to the virtual machines that run a whole operating
system. **Bytecode** is the list of instructions it follows. Python and Java run
your code in a similar way.

A style rule is nested JSON, so a program reads it into a tree. It could walk
that tree for every feature. ml-style-vm turns the tree into bytecode first and
runs that. Here is the width rule from the example in both forms.

![The width rule as a tree of nine boxes, and as a list of five instructions.](images/how-it-works/tree-vs-bytecode.svg)

A tile can hold thousands of features, and each rule may run for every one of
them. The bytecode steps sit side by side in memory, and names such as `class`
have already been replaced by numbered positions. [ADR 0001](adr/0001-bytecode-vm.md)
explains why the project stops at bytecode and doesn't generate machine code.

### Watch it run

Slots hold the feature's values. The VM also keeps one result, which changes as
the steps run.

![Road A runs steps 1, 2 and 3 and gets 6. Road D runs step 1, jumps to step 4 and gets 1.](images/how-it-works/running-a-program.svg)

Vector tiles store each distinct word once, however many roads use it. The VM
looks up the number for `"primary"` the first time it meets the word in a tile
and reuses it for the other primary roads.

## From style to map in three stages

Work done in an earlier stage doesn't have to be repeated for each feature.

![Compile runs once per style, prepare runs once per zoom or tile, and run happens for every feature.](images/how-it-works/pipeline.svg)

1. **Compile.** Read the style JSON into a tree and report mistakes, such as
   dividing a color by two. Then break each rule into tiny steps and write them
   out as bytecode.
2. **Prepare.** A rule can change with the zoom level. For those rules, build a
   shorter program with only the part that applies now. Filters for several layers
   can also be combined into one program here. These programs are kept and reused,
   but a filter plan holds only the four most recent zoom ranges. Then note which
   slot each property name in the tile belongs to.
3. **Run.** Fill the slots from one feature and run the filter. If the feature
   passes, run the paint and layout rules. Repeat for the next feature.

### One tile, step by step

The filter decides whether a layer shows a feature. The paint and layout rules
set its color, width, text and so on. They run only for features that pass the
filter.

![Roads A, C and D pass the filter and get a width. Roads B and E are skipped.](images/how-it-works/one-tile.svg)

## How it avoids work

| Shortcut | Example |
| --- | --- |
| Do fixed math while compiling | `["*", 3, 4]` is stored as `12`. |
| Drop other zoom levels | A width that blends from `1` at zoom 10 to `["get", "width"]` at zoom 14 compiles to 14 instructions. Prepared for zoom 12, it has 7. |
| Remember answers | If a rule reads only `class`, the answer for `"primary"` can be reused for the next primary road. |
| Check filters together | One program can test up to 31 filters and share the questions they have in common. |

## When the VM can't answer

Suppose a primary road has the width `"wide"`. Step 2 needs a number, so the VM
stops and a second evaluator walks the original tree for that road. The tree
can't use the value either, so the road gets the default width and no error is
reported. To see the error, call `try_evaluate`, which returns it in place of the
default.

Rules that the compiler doesn't support also use the tree. To see which of your
rules do, run [`ml-style explain`](style-tools.md).

## Where to look in the code

| Step | Source |
| --- | --- |
| Read and check the JSON | [`src/parse/`](../src/parse/mod.rs) and [`src/compile.rs`](../src/compile.rs) |
| Simplify into tiny steps | [`src/compiler/lower.rs`](../src/compiler/lower.rs) |
| Write and run bytecode | [`src/compiler/bytecode.rs`](../src/compiler/bytecode.rs) |
| Prepare for a zoom | [`src/compiler/zoom.rs`](../src/compiler/zoom.rs) |
| Match names and fill slots | [`src/compiler/tile_inputs.rs`](../src/compiler/tile_inputs.rs) and [`src/compiler/input.rs`](../src/compiler/input.rs) |
| Filter, then paint and layout | [`src/style/batch/layer.rs`](../src/style/batch/layer.rs) and [`src/style/batch/property.rs`](../src/style/batch/property.rs) |

Instruction names in the figures, such as `CheckedLoad`, match the source. The
compiler builds the list from the last step to the first, so its internal
numbering runs the other way. The figures and counts leave out `Bail`, the
instruction for the case where the VM gives up.
