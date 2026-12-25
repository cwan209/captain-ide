//! What an element needs before a click or typing: some controls take no key or mouse input from
//! Chrome's own events (a `<select>`, a date), and some clicks would land on something else. Either
//! way the agent hears it, instead of a success that did nothing.

use captain_protocol::{CaptainError, ErrorCode};
use serde_json::{Value, json};

use super::{Session, err};
use crate::domains::browser::cdp::unanswered;

/// `done`: handled here. `null`: go on with real input. Anything else: why it can't be done. No
/// page text in the reasons: they reach the agent outside the fence.
const CLICK: &str = r"function(){
  const el=this, tag=el.tagName;
  if(!tag) return null;
  if(el.matches(':disabled')) return 'is disabled';
  if(tag==='OPTION'){
    const s=el.closest('select');
    if(!s) return null;
    if(s.disabled) return 'is disabled';
    el.selected=s.multiple?!el.selected:true;
    for(const t of ['input','change']) s.dispatchEvent(new Event(t,{bubbles:true}));
    return 'done';
  }
  if(tag==='INPUT'&&el.type==='file') return 'opens a file picker: capi browser upload chooses the file';
  const root=el.getRootNode(), b=el.getClientRects()[0];
  if(!b||!root.elementFromPoint||(root.host&&root.host.tagName==='INPUT')) return null;
  const hit=root.elementFromPoint(b.x+b.width/2,b.y+b.height/2);
  if(!hit||el.contains(hit)||hit.contains(el)) return null;
  const labels=[...(el.labels||[]),el.closest('label')];
  if(labels.some(l=>l&&l.contains(hit))) return null;
  // A hidden checkbox under its neighbours, such as the stars of a rating: its label is what one sees.
  if(tag==='INPUT'&&(el.type==='checkbox'||el.type==='radio')) for(const l of labels){
    const m=l&&l.getClientRects()[0], on=m&&root.elementFromPoint(m.x+m.width/2,m.y+m.height/2);
    if(on&&l.contains(on)){l.click();return 'done';}
  }
  return 'is covered by another element';
}";

const FILL: &str = r"function(text){
  const host=this.getRootNode().host;
  const el=host&&host.tagName==='INPUT'?host:this;
  const tag=el.tagName, type=tag==='INPUT'?el.type:'';
  const said=()=>{for(const t of ['input','change']) el.dispatchEvent(new Event(t,{bubbles:true}));return 'done';};
  if(!tag) return 'does not take text';
  if(el.matches(':disabled')) return 'is disabled';
  if(el.readOnly) return 'is read-only';
  if(tag==='SELECT'){
    const all=[...el.options], want=text.trim();
    const o=all.find(o=>o.label.trim()===want)||all.find(o=>o.value===want);
    if(!o) return 'has no such option: the snapshot lists them';
    if(o.disabled) return 'has that option, but it is disabled';
    el.focus();o.selected=true;
    return said();
  }
  if(type==='file') return 'takes files: capi browser upload chooses them';
  if(['checkbox','radio','button','submit','reset','image'].includes(type)) return 'does not take text: click it';
  if(type==='number'&&text.trim()&&isNaN(text.trim())) return 'takes only a number';
  const form={date:'2026-12-31',time:'23:59','datetime-local':'2026-12-31T23:59',month:'2026-12',week:'2026-W52',color:'#1e90ff',range:'50'}[type];
  if(form){
    const old=el.value;
    const set=Object.getOwnPropertyDescriptor(el.ownerDocument.defaultView.HTMLInputElement.prototype,'value').set;
    set.call(el,text);
    const took=type==='color'?el.value===text.toLowerCase():type==='range'?+el.value===+text:!text||el.value!=='';
    if(!took){set.call(el,old);return 'does not take that value: write it like '+form;}
    el.focus();
    return said();
  }
  el.scrollIntoView({block:'center'});el.focus();
  const at=el.getRootNode().activeElement;
  if(!at||!(at.isContentEditable||at.editContext||at.shadowRoot||at.tagName==='INPUT'||at.tagName==='TEXTAREA'||at.tagName==='IFRAME')) return 'does not take text';
  if(typeof el.select==='function'){el.select();}
  else{const d=el.ownerDocument,r=d.createRange();r.selectNodeContents(el);const s=d.defaultView.getSelection();s.removeAllRanges();s.addRange(r);}
  return null;
}";

/// A field of one line takes text key by key: some listen to keys only, and a code of six digits is
/// often six fields, each handing the focus on. An editor must not: it closes brackets by itself.
const ONE_LINE: &str = "function(){ return this.tagName==='INPUT'?'done':null; }";

/// A code editor that keeps its text and selection to itself: only its own key selects all.
const OWN_TEXT: &str = r"function(){
  return this.editContext||this.closest&&this.closest('.monaco-editor,.CodeMirror,.ace_editor')?'done':null;
}";

/// Longer text goes in at once.
const MAX_KEYS: usize = 200;

impl Session {
    pub(super) async fn keeps_own_text(
        &self,
        session: &str,
        node: i64,
        r: &str,
    ) -> Result<bool, CaptainError> {
        self.on_element(session, node, r, OWN_TEXT, json!([])).await
    }

    /// Whether `text` goes into this element key by key.
    pub(super) async fn by_keys(
        &self,
        session: &str,
        node: i64,
        r: &str,
        text: &str,
    ) -> Result<bool, CaptainError> {
        let plain = text.len() <= MAX_KEYS && text.bytes().all(|b| (b' '..=b'~').contains(&b));
        Ok(plain
            && self
                .on_element(session, node, r, ONE_LINE, json!([]))
                .await?)
    }

    /// Whether the click is already done; an error when it would not reach the element.
    pub(super) async fn before_click(
        &self,
        session: &str,
        node: i64,
        r: &str,
    ) -> Result<bool, CaptainError> {
        self.on_element(session, node, r, CLICK, json!([])).await
    }

    /// Whether the value is already set; otherwise the element has the focus, its text selected.
    pub(super) async fn before_typing(
        &self,
        session: &str,
        node: i64,
        r: &str,
        text: &str,
    ) -> Result<bool, CaptainError> {
        let args = json!([{ "value": text }]);
        self.on_element(session, node, r, FILL, args).await
    }

    pub(super) async fn on_element(
        &self,
        session: &str,
        node: i64,
        r: &str,
        function: &str,
        args: Value,
    ) -> Result<bool, CaptainError> {
        match self.ask_element(session, node, r, function, args).await? {
            Some(done) if done == "done" => Ok(true),
            Some(why) => Err(err(ErrorCode::Conflict, format!("{r} {why}"))
                .with_hint("capi browser snapshot or screenshot shows the page as it is now")),
            None => Ok(false),
        }
    }

    /// The text that `function` gives, called on the element in its own frame.
    pub(super) async fn ask_element(
        &self,
        session: &str,
        node: i64,
        r: &str,
        function: &str,
        args: Value,
    ) -> Result<Option<String>, CaptainError> {
        let obj = self
            .cdp
            .call(
                "DOM.resolveNode",
                json!({ "backendNodeId": node }),
                Some(session),
            )
            .await
            .map_err(|e| gone_or(e, r))?;
        let object_id = obj
            .pointer("/object/objectId")
            .cloned()
            .ok_or_else(|| stale(r))?;
        let said = self
            .until_dialog(
                "Runtime.callFunctionOn",
                json!({
                    "objectId": object_id, "functionDeclaration": function,
                    "arguments": args, "returnByValue": true,
                }),
                Some(session),
            )
            .await?;
        Ok(said
            .pointer("/result/value")
            .and_then(Value::as_str)
            .map(str::to_owned))
    }
}

/// Why an element could not be asked: its page says nothing, or it is gone.
pub(super) fn gone_or(e: CaptainError, r: &str) -> CaptainError {
    if unanswered(&e) { e } else { stale(r) }
}

fn stale(r: &str) -> CaptainError {
    err(ErrorCode::NotFound, format!("{r} is no longer on the page"))
        .with_hint("run capi browser snapshot again for fresh refs")
}
