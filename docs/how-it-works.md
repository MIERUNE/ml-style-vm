# How it works

A map style is a set of rules, such as "hide paths" or "draw primary roads
wider". ml-style-vm applies those rules to map data. For each road, building or
place (a *feature*), it works out whether to show it and how it should look.
Your renderer then does the drawing.

![Five roads and a style go into ml-style-vm. Three roads come out orange with widths 6, 4 and 1, and two paths are hidden.](images/how-it-works/what-it-does.svg)

The figures use this [road style](examples/roads.json). You can
[inspect its rules with the CLI](style-tools.md#inspect-the-example-style)
without downloading a map.

## What is a bytecode VM?

A **virtual machine** (VM) here is a small program that acts like a very simple
computer. It is unrelated to the virtual machines that run a whole operating
system. **Bytecode** is the list of instructions it follows. Python and Java run
your code in a similar way.

A style rule is nested JSON, so a program reads it into a tree. It could walk
that tree for every feature. ml-style-vm turns the tree into bytecode first and
runs that. Here is the width rule from the example in both forms.

![The width rule as a tree of nine boxes, and as a list of five instructions.](images/how-it-works/tree-vs-bytecode.svg)

A tile can hold thousands of features, and each rule may run for every one of them. The bytecode steps sit side by side in memory, and names such as `class` have already been replaced by numbered positions. [ADR 0002](decisions/0002-bytecode-vm.md) explains why the project stops at bytecode and doesn't generate machine code.

### Watch it run

Slots hold the feature's values. The VM also keeps one result, which changes as
the steps run.

![Road A runs steps 1, 2 and 3 and gets 6. Road D runs step 1, jumps to step 4 and gets 1.](images/how-it-works/running-a-program.svg)

Vector tiles store each distinct word once, however many roads use it. The VM
looks up the number for `"primary"` the first time it meets the word in a tile
and reuses it for the other primary roads.

## From style to map in three stages

A style changes rarely, the zoom and tile change as people move the map, and
there are thousands of features. So the work is split into three stages, and
anything that can be done in an earlier stage is.

![Compile runs once per style, prepare runs once per zoom or tile, and run happens for every feature.](images/how-it-works/pipeline.svg)

### Compile

This stage turns each rule into bytecode. The figure follows the width rule.

![The width rule is read as JSON, checked as a typed tree, simplified to slots and numbers, and written as five instructions.](images/how-it-works/compile.svg)

1. **Read.** The rule arrives as nested JSON.
2. **Check.** The JSON becomes a tree, and every part gets a type such as number,
   color or yes/no. If the types don't fit together, you get an error that points
   to the part at fault. Math on fixed numbers is also done here.
3. **Simplify.** Property names become slot positions, and words become numbers.
   What's left is a set of small steps that work only on numbers.
4. **Write.** The steps are written out as a list, with jumps where the rule has a
   choice.

Not every rule ends up as bytecode. A fixed color is already an answer, and a
rule that depends only on zoom has the same answer for every feature, so that
answer is worked out once and reused.

### Prepare

The bytecode from the first stage works at any zoom and for any tile. This stage
fits it to the ones on screen.

![At zoom 12, two of four layers are kept, a zoom rule is cut from 14 instructions to 7, and two names in the tile are matched to slots.](images/how-it-works/prepare.svg)

1. **Pick layers.** A layer can have a zoom range. Your renderer
   [selects the visible layers](usage.md#evaluate-a-group-of-layers)
   before asking the VM to evaluate their rules.
2. **Settle the zoom.** Our width rule is the same at every zoom, so the figure
   uses another one, which blends from `1` at zoom 10 to the road's own width at
   zoom 14. At zoom 12 only the middle part applies, so a shorter program is
   built for it. Filters for several layers can also be combined into one program
   here. These programs are kept and reused, but a filter plan holds only the four
   most recent zoom ranges.
3. **Match names.** A vector tile lists its property names once, and its features refer
   to them by position. Matching that list to the slots once means that no feature
   has to look up a name. The [tile dictionary example](usage.md#read-vector-tile-attributes)
   shows how roads A and B share the names `class` and `width`.

### Run

This stage repeats for every feature. The figure follows two roads.

![Road A passes the filter and comes out orange and 6 wide. Road B is skipped by the filter, so its other rules never run.](images/how-it-works/run.svg)

1. **Feature.** The renderer hands over one road with its properties.
2. **Filter.** The road's values go into the filter's slots, and the filter
   decides whether this layer shows it. If not, the work ends here.
3. **Paint and layout.** These rules set the color, width, text and so on. Each
   one that has bytecode fills its own slots and runs.
4. **Answer.** The renderer gets the values and draws the road.

Here is the same stage for all five roads.

![Roads A, C and D pass the filter and get a width. Roads B and E are skipped.](images/how-it-works/one-tile.svg)

The [Rust example](usage.md#evaluate-five-roads) runs all five roads
through this layer and checks the widths and color of A, C and D.

## More ways it avoids work

- **Remember answers.** If a rule reads only `class`, the answer for `"primary"`
  can be reused for the next primary road.
- **Check filters together.** One combined program can test up to 31 filters and
  share the questions they have in common.

Since v0.2.3, a renderer can also save work when drawing or editing a style.

- **Write many results at once.** For the roads that passed the filter,
  `PaintScan` can write widths into one array of numbers and colors into
  another array of RGBA values. The renderer can reuse both arrays.
- **Reuse compiled rules.** When you [edit a layer](usage.md#apply-a-batch-of-layer-edits)
  with `LayerEditor`, changing the road color can leave the compiled width
  rule intact.
- **Reuse groups when colors change.** Suppose a `match` rule colors roads by
  `class`. The renderer can save each road's palette index. If only the colors
  change, it can use the same indices with the new palette. If a road changes
  class, it needs a fresh lookup.

## When the VM can't answer

Suppose a primary road has the width `"wide"`. Step 2 needs a number, so the VM
stops and a second evaluator walks the original tree for that road. The tree
can't use the value either, so the road gets the default width and no error is
reported. The [error handling example](usage.md#error-handling) shows how
to use `try_evaluate` to tell a fallback from an intentional width of 1.

Rules that the compiler doesn't support also use the tree. To see which of your
rules do, run [`ml-style explain`](style-tools.md#evaluation-plans-and-tile-inputs).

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
