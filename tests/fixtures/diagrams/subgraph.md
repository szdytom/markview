# Flowchart with a left-to-right subgraph

```mermaid
flowchart TB
    subgraph L
        direction LR
        A --> B --> C --> D --> E --> F
    end
    L --> K
    K --> R
    class A,B,C,D,E,F support;
    class K,R core;
    classDef core fill:#edf4fc,stroke:#537ba3,color:#162c46,stroke-width:1.5px;
    classDef support fill:#f4f5f7,stroke:#909ba6,color:#263746;
    style L fill:#ffffff,stroke:#909ba6;
```
