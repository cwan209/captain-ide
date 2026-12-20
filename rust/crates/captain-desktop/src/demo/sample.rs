//! Fixed content for the demo window, so screenshots are reproducible.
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
