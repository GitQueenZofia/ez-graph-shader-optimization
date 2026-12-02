# ez-graph-shader-optimization

An optimizer of GLSL shaders based on e-graphs and equality saturation, built with the [`egg`](https://github.com/egraphs-good/egg) library.

The optimizer parses a shader, stores all its expressions in an e-graph, applies rewrite rules to all of them at once, extracts the cheapest equivalent program according to a cost function and generates GLSL code again.

## Requirements

- [Rust](https://www.rust-lang.org/tools/install) (edition 2024)
- [`clang-format`](https://clang.llvm.org/docs/ClangFormat.html) available in `PATH`, used to format the generated code

## Building

```
cargo build --release
```

The executable is `target/release/ez_graph` (`ez_graph.exe` on Windows).

## Usage

```
ez_graph shader.frag -o out.frag --unroll 4 --report run.json
```

Without `-o`, the result is written next to the input as `<input>_optimized.<ext>`.

| option | description |
|---|---|
| `-o, --output <PATH>` | where to write the optimized shader |
| `--report <PATH>` | write a JSON summary of the run |
| `-d, --debug` | save the tokens, the AST and the optimized AST next to the input |
| `-q, --quiet` | print only errors and warnings |
| `--unroll <FACTOR>` | unroll `for` loops: up to `FACTOR` iterations completely, longer loops `FACTOR` iterations per step (default `0`, no unrolling) |
| `--no-cse` | don't replace common subexpressions with temporary variables |
| `--time-limit <SECONDS>` | time limit of equality saturation (default `600`) |
| `--node-limit <NODES>` | node limit of equality saturation (default `1000000`) |
| `--iter-limit <ITERATIONS>` | iteration limit of equality saturation (default `100`) |
