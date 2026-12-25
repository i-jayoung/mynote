# MyNote · Markdown 示例

[跳到图表](#图表) · [跳到公式](#公式) · [跳到折叠内容](#折叠内容)

文字与列表
---------

**加粗**、*强调*、~~删除~~、`行内代码` 与 [链接][link]。这里有脚注[^1]。

==重要信息== · X^2^ · H~2~O · :rocket:

> [!TIP]
> 点击标题下方的链接，可以在同一篇笔记里跳转。

- [x] 准备素材
- [ ] 检查预览
  - 表格
  - 图表

| 项目 | 状态 | 进度 |
| :--- | :---: | ---: |
| 设计 | 完成 | 100% |
| 开发 | 进行中 | 70% |

<progress value="7" max="10"></progress> 70%

## 图表

```mermaid
flowchart LR
    A[收集想法] --> B{需要行动吗}
    B -->|是| C[加入待办]
    B -->|否| D[归档]
```

```chart
type: bar
title: 每周记录
labels: [周一, 周二, 周三, 周四, 周五]
series:
  - label: 新增
    data: [7, 9, 6, 11, 10]
  - type: line
    label: 已完成
    data: [3, 6, 8, 7, 9]
```

```echarts
{"title":{"text":"本周时间分配"},"series":[{"type":"pie","radius":["40%","70%"],"data":[{"name":"工作","value":52},{"name":"学习","value":28},{"name":"阅读","value":20}]}]}
```

```mermaid
sequenceDiagram
    Alice->>Bob: 草稿
    Bob-->>Alice: 反馈
```

```mindmap
  root((笔记))
    整理
      标签
      归档
    编辑
      分屏
      预览
```

## 公式

行内公式 $E=mc^2$。

$$
\frac{-b\pm\sqrt{b^2-4ac}}{2a}
$$

```math
\sum_{i=1}^{n}i=\frac{n(n+1)}{2}
```

## 折叠内容

<details open>
<summary>查看示例代码</summary>

```rust
let message = "你好，MyNote！";
```

</details>

[link]: https://example.org/
[^1]: 这是一条脚注。
