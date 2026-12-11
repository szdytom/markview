# Mermaid compatibility

## Flowchart front matter

```mermaid
---
config:
  layout: grid
---
flowchart LR
    A[文档] --> B{Review}
    B -->|Yes| C[Publish]
    B -->|No| D[Revise]
```

```mermaid
---
config:
  layout: layered
---
flowchart LR
    A[Read] --> B["$$x^2 + y^2$$"] --> C[Export]
```

## State transitions

```mermaid
stateDiagram-v2
    [*] --> Draft
    Draft --> Review: submit
    Review --> Draft: revise
    Review --> Published: approve
    Published --> [*]
```

## Entity relationships

```mermaid
erDiagram
    READER ||--o{ BOOKMARK : owns
    DOCUMENT ||--o{ BOOKMARK : has
    BOOKMARK {
        string document
        int page
    }
```

## Gantt chart

```mermaid
gantt
    dateFormat YYYY-MM-DD
    todayMarker off
    section Export
    Prepare :prep, 2026-12-01, 2d
    Review :after prep, 3d
```
