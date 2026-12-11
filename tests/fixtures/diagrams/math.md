# Mermaid math

```mermaid
flowchart LR
    A["Input $$x_1$$"] -->|"$$\frac{1}{2}$$"| B["$$\frac{x_1}{\sqrt{y}}$$"]
    B --> C["$$\sum_{i=1}^{n} i = \frac{n(n+1)}{2}$$"]
    C --> D["Colors $$x + \textcolor{red}{y}$$<br/>Roots $$\sqrt{a^2+b^2}$$"]
```

```mermaid
sequenceDiagram
    participant A as Input $$x$$
    participant B as Output $$y$$
    A->>B: Compute $$y = x^2$$
    Note over B: $$\int_0^1 x^2\,dx = \frac{1}{3}$$
    B-->>A: Result $$\frac{1}{3}$$
```
