# 接口限流方案

先说结论：**“令牌桶”**比固定窗口合适，突发请求也能*平滑*处理。相关代码在 `src/limit.rs`，~~旧的计数器~~可以删掉，细节见 [Tokio 文档](https://docs.rs/tokio) 或 https://example.com/rate-limit。

## 对比

| 方案 | 突发流量 | 每秒上限 | 说明 |
|---|:-:|--:|---|
| 固定窗口 | 差 | 1,000 | 窗口交界处会放过两倍的量 |
| 滑动窗口 | 一般 | 1,000 | 要存每次请求的时间，`Vec<Instant>` 很占内存，请求一多就要清理 |
| **令牌桶** | 好 | 1,200 | 只存两个数 |

## 怎么做

1. 先加配置项
   默认每秒 100 个
2. 再写中间件：
   - 拿不到令牌就回 429
   - 带上 `Retry-After`
     - 单位是秒
3. 压测
- [x] 写好单元测试
- [ ] 上线前再压一次

> 注意：多台机器时要共用一份计数，
> 否则上限会**翻倍**。

```rust
pub struct Bucket {
    tokens: f64,
    last: Instant, // 上次补充的时间
}

impl Bucket {
    pub fn take(&mut self, rate: f64) -> bool {
        let now = Instant::now();
        self.tokens = (self.tokens + (now - self.last).as_secs_f64() * rate).min(rate);
        self.last = now;
        self.tokens >= 1.0 && { self.tokens -= 1.0; true }
    }
}
```

---

做完后跑一遍 `cargo test` 就行。

再来几种代码：

```python
# 统计每个词出现几次
def count(path: str, top: int = 10) -> list[tuple[str, int]]:
    """读文件，
    回最常见的几个"""
    with open(path, encoding="utf-8") as f:
        words = f.read().split()
    return Counter(words).most_common(top)
```

```json
{ "name": "edith", "版本": 0.1, "ready": true, "tags": ["rust", "wgpu"] }
```

```bash
cd ~/项目 && grep -rn "TODO" src | wc -l   # 还剩多少
export EDITH_HOME="$HOME/.edith"
```

```diff
-    let old = 1;
+    let new = 2;
```
