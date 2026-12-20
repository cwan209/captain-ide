//! Fixed content for the demo window, so screenshots are reproducible.
use super::tree::layout::{NodeState, TreeNode};

pub const PLAN: &str = "# 计划：给 capi 加重试\n\n\
目标：网络抖动时 `capi` 不要直接失败。\n\n\
## 步骤\n\n\
1. 在 **client 层**加指数退避，最多重试 3 次。\n\
2. 只重试幂等调用（`task.list`、`task.show`），写操作不重试。\n\
3. 给每次重试打日志，方便 `capi doctor` 查。\n\n\
## 验收\n\n\
- 断网 2 秒再恢复，`capi task list` 成功。\n\
- 写操作在断网时报错，不会重复提交。\n";

pub const PATCH: &str = r#"diff --git a/src/client.rs b/src/client.rs
--- a/src/client.rs
+++ b/src/client.rs
@@ -10,6 +10,17 @@ impl Client {
     pub fn call(&self, method: &str, params: Value) -> Result<Value> {
-        let reply = self.send(method, &params)?;
-        Ok(reply)
+        let mut delay = Duration::from_millis(200);
+        for attempt in 0..=MAX_RETRIES {
+            match self.send(method, &params) {
+                Ok(reply) => return Ok(reply),
+                Err(e) if is_idempotent(method) && attempt < MAX_RETRIES => {
+                    tracing::warn!(%method, attempt, "retrying: {e}");
+                    std::thread::sleep(delay);
+                    delay *= 2;
+                }
+                Err(e) => return Err(e),
+            }
+        }
+        unreachable!()
     }
 
     fn send(&self, method: &str, params: &Value) -> Result<Value> {
"#;

#[must_use]
pub fn tree() -> Vec<TreeNode> {
    let n = |id: &str, parent: Option<usize>, title: &str, state: NodeState| TreeNode {
        id: id.into(),
        parent,
        title: title.into(),
        state,
    };
    vec![
        n("root", None, "capi 网络重试", NodeState::Running),
        n("client", Some(0), "client 层退避", NodeState::Running),
        n("idem", Some(0), "幂等调用清单", NodeState::NeedsYou),
        n("logs", Some(0), "重试日志", NodeState::Todo),
        n("backoff", Some(1), "指数退避", NodeState::Done),
        n("tests", Some(1), "断网测试", NodeState::Running),
        n("doctor", Some(3), "doctor 展示", NodeState::Draft),
    ]
}
