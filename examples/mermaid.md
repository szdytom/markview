# Mermaid diagrams

A fenced block whose info string is `mermaid` is drawn as a diagram. The
diagram is measured and rasterised locally, so it works without a network and
appears in the window, in `--render` PNG output and in `--pdf`.

```mermaid
flowchart LR
	A[Markdown] --> B{Info string?}
	B -->|mermaid| C[Render diagram]
	B -->|other| D[Code block]
	C --> E[Image scheduler]
	E --> F[Reader and PDF]
```

Extra words after the language are ignored, so this is still a diagram:

```mermaid title="Reading order"
sequenceDiagram
	participant R as Reader
	participant W as Worker
	R->>W: open document.md
	W-->>R: readable prefix
	R->>W: reflow
	W-->>R: cached geometry
```

Use `$$…$$` for LaTeX math in labels. Ratex renders formulas locally as vectors,
including in PDF exports. Text and math can share a label; invalid formulas
remain literal.

```mermaid
flowchart LR
	A["Input $$x_1$$"] -->|"$$\frac{1}{2}$$"| B["$$\frac{x_1}{\sqrt{y}}$$"]
```

An unsupported or malformed diagram keeps its place as an error placeholder
instead of breaking the document:

```mermaid
flowchart LR
	subgraph Unclosed
	A --> B
```

Ordinary fences stay code, even when they mention Mermaid:

```rust
fn main() {
	println!("mermaid:");
}
```
