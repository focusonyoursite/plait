//! Zero-dependency WebAssembly C-ABI bridge for any `DomainKernel` (wired to `SvgKernel`).

use plait_domain_svg::{CanvasItem, SvgKernel};
use plait_kernel::{DomainKernel, ExportOpts, Session};
use plait_lang::eval_script;
use serde_json::json;
use std::cell::RefCell;
use std::collections::BTreeMap;

type AppSession = Session<CanvasItem>;

const KERNEL: SvgKernel = SvgKernel;

struct WasmState {
    next_id: u32,
    sessions: BTreeMap<u32, AppSession>,
    result_buf: Vec<u8>,
    result_is_err: u32,
}

impl WasmState {
    fn new() -> Self {
        Self {
            next_id: 1,
            sessions: BTreeMap::new(),
            result_buf: Vec::new(),
            result_is_err: 0,
        }
    }

    fn set_ok_bytes(&mut self, bytes: Vec<u8>) -> u32 {
        self.result_buf = bytes;
        self.result_is_err = 0;
        self.result_buf.len() as u32
    }

    fn set_ok_str(&mut self, s: impl Into<String>) -> u32 {
        self.set_ok_bytes(s.into().into_bytes())
    }

    fn set_err(&mut self, msg: impl Into<String>) -> u32 {
        self.result_buf = msg.into().into_bytes();
        self.result_is_err = 1;
        self.result_buf.len() as u32
    }
}

thread_local! {
    static STATE: RefCell<WasmState> = RefCell::new(WasmState::new());
}

unsafe fn read_utf8(ptr: *const u8, len: usize) -> Result<String, String> {
    if len == 0 {
        return Ok(String::new());
    }
    let slice = unsafe { std::slice::from_raw_parts(ptr, len) };
    std::str::from_utf8(slice)
        .map(|s| s.to_string())
        .map_err(|e| format!("invalid utf-8: {e}"))
}

#[unsafe(no_mangle)]
pub extern "C" fn plait_alloc(len: usize) -> *mut u8 {
    let mut buf = Vec::<u8>::with_capacity(len.max(1));
    let ptr = buf.as_mut_ptr();
    std::mem::forget(buf);
    ptr
}

#[unsafe(no_mangle)]
pub extern "C" fn plait_dealloc(ptr: *mut u8, len: usize) {
    if !ptr.is_null() {
        unsafe {
            let _ = Vec::from_raw_parts(ptr, 0, len.max(1));
        }
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn plait_result_ptr() -> *const u8 {
    STATE.with(|st| st.borrow().result_buf.as_ptr())
}

#[unsafe(no_mangle)]
pub extern "C" fn plait_result_len() -> u32 {
    STATE.with(|st| st.borrow().result_buf.len() as u32)
}

#[unsafe(no_mangle)]
pub extern "C" fn plait_result_is_err() -> u32 {
    STATE.with(|st| st.borrow().result_is_err)
}

#[unsafe(no_mangle)]
pub extern "C" fn plait_result_clear() {
    STATE.with(|st| {
        let mut s = st.borrow_mut();
        s.result_buf.clear();
        s.result_buf.shrink_to_fit();
        s.result_is_err = 0;
    });
}

#[unsafe(no_mangle)]
pub extern "C" fn plait_spec(gbnf: u32) -> u32 {
    let text = if gbnf != 0 {
        KERNEL.spec_gbnf()
    } else {
        KERNEL.spec()
    };
    STATE.with(|st| st.borrow_mut().set_ok_str(text))
}

#[unsafe(no_mangle)]
pub extern "C" fn plait_spec_topic(topic_ptr: *const u8, topic_len: usize) -> u32 {
    let topic = match unsafe { read_utf8(topic_ptr, topic_len) } {
        Ok(s) => s,
        Err(e) => return STATE.with(|st| st.borrow_mut().set_err(e)),
    };
    STATE.with(|st| {
        let mut s = st.borrow_mut();
        match KERNEL.spec_topic(&topic) {
            Ok(text) => s.set_ok_str(text),
            Err(e) => s.set_err(e),
        }
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn plait_session_new() -> u32 {
    STATE.with(|st| {
        let mut s = st.borrow_mut();
        let id = s.next_id;
        s.next_id = s.next_id.wrapping_add(1).max(1);
        s.sessions.insert(id, Session::new());
        id
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn plait_session_free(id: u32) {
    STATE.with(|st| {
        st.borrow_mut().sessions.remove(&id);
    });
}

#[unsafe(no_mangle)]
pub extern "C" fn plait_session_eval(
    id: u32,
    code_ptr: *const u8,
    code_len: usize,
    strict: u32,
) -> u32 {
    let code = match unsafe { read_utf8(code_ptr, code_len) } {
        Ok(s) => s,
        Err(e) => return STATE.with(|st| st.borrow_mut().set_err(e)),
    };
    STATE.with(|st| {
        let mut s = st.borrow_mut();
        let Some(session) = s.sessions.get_mut(&id) else {
            return s.set_err(format!("invalid session id {id}"));
        };
        session.strict_mode = strict != 0;
        match eval_script(&KERNEL, session, &code) {
            Ok(obs) => {
                let payload = serde_json::to_string(&obs)
                    .unwrap_or_else(|e| json!({ "ok": false, "text": format!("ERR: {e}") }).to_string());
                s.set_ok_str(payload)
            }
            Err(e) => s.set_err(e),
        }
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn plait_session_inspect(id: u32) -> u32 {
    STATE.with(|st| {
        let mut s = st.borrow_mut();
        let Some(session) = s.sessions.get_mut(&id) else {
            return s.set_err(format!("invalid session id {id}"));
        };
        let obs = session.observe(0.0, None);
        let payload = serde_json::to_string(&obs)
            .unwrap_or_else(|e| json!({ "ok": false, "text": format!("ERR: {e}") }).to_string());
        s.set_ok_str(payload)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn plait_session_tx(
    id: u32,
    action_ptr: *const u8,
    action_len: usize,
    tag_ptr: *const u8,
    tag_len: usize,
) -> u32 {
    let action = match unsafe { read_utf8(action_ptr, action_len) } {
        Ok(s) => s,
        Err(e) => return STATE.with(|st| st.borrow_mut().set_err(e)),
    };
    let tag = match unsafe { read_utf8(tag_ptr, tag_len) } {
        Ok(s) if !s.is_empty() => s,
        Ok(_) => "default".to_string(),
        Err(e) => return STATE.with(|st| st.borrow_mut().set_err(e)),
    };
    STATE.with(|st| {
        let mut s = st.borrow_mut();
        let Some(session) = s.sessions.get_mut(&id) else {
            return s.set_err(format!("invalid session id {id}"));
        };
        let res: Result<String, String> = match action.as_str() {
            "checkpoint" => {
                session.checkpoint(&tag);
                Ok(format!("OK checkpoint '{tag}' saved (items={})", session.item_names().len()))
            }
            "rollback" => session
                .rollback(&tag)
                .map(|_| format!("OK rolled back to '{tag}'\n{}", session.observe(0.0, None).text))
                .map_err(|e| e.to_string()),
            "undo" => session
                .undo()
                .map(|_| format!("OK undo\n{}", session.observe(0.0, None).text))
                .map_err(|e| e.to_string()),
            "reset" => {
                session.reset();
                Ok("OK session reset".into())
            }
            other => Err(format!("unknown tx action '{other}'")),
        };
        match res {
            Ok(msg) => s.set_ok_str(msg),
            Err(e) => s.set_err(e),
        }
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn plait_session_export(
    id: u32,
    ext_ptr: *const u8,
    ext_len: usize,
    target_ptr: *const u8,
    target_len: usize,
    size: u32,
    bundle: u32,
) -> u32 {
    let ext = match unsafe { read_utf8(ext_ptr, ext_len) } {
        Ok(s) => s.trim_start_matches('.').to_ascii_lowercase(),
        Err(e) => return STATE.with(|st| st.borrow_mut().set_err(e)),
    };
    let target_opt = match unsafe { read_utf8(target_ptr, target_len) } {
        Ok(s) if !s.is_empty() => Some(s),
        Ok(_) => None,
        Err(e) => return STATE.with(|st| st.borrow_mut().set_err(e)),
    };
    let opts = ExportOpts {
        size: if size == 0 { 512 } else { size as usize },
        bundle: bundle != 0,
    };
    STATE.with(|st| {
        let mut s = st.borrow_mut();
        let Some(session) = s.sessions.get(&id) else {
            return s.set_err(format!("invalid session id {id}"));
        };
        match KERNEL.export_bytes(session, &ext, target_opt.as_deref(), &opts) {
            Ok(bytes) => s.set_ok_bytes(bytes),
            Err(e) => s.set_err(e),
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn take_result() -> Result<Vec<u8>, String> {
        let ptr = plait_result_ptr();
        let len = plait_result_len() as usize;
        let is_err = plait_result_is_err() != 0;
        let bytes = if len == 0 {
            Vec::new()
        } else {
            unsafe { std::slice::from_raw_parts(ptr, len) }.to_vec()
        };
        if is_err {
            Err(String::from_utf8(bytes).unwrap())
        } else {
            Ok(bytes)
        }
    }

    fn take_str() -> Result<String, String> {
        take_result().map(|b| String::from_utf8(b).unwrap())
    }

    #[test]
    fn test_plait_wasm_spec_and_lifecycle() {
        plait_spec(0);
        assert!(take_str().unwrap().contains("Plait-SVG"));

        plait_spec(1);
        assert!(take_str().unwrap().contains("pipe-op"));

        let topic = b"style";
        plait_spec_topic(topic.as_ptr(), topic.len());
        assert!(take_str().unwrap().contains("fill"));

        let id = plait_session_new();
        let code = b"box = rect(50, 30) | fill(\"#10b981\")";
        plait_session_eval(id, code.as_ptr(), code.len(), 1);
        let obs: serde_json::Value = serde_json::from_str(&take_str().unwrap()).unwrap();
        assert_eq!(obs["ok"], true);

        let ext = b"svg";
        plait_session_export(id, ext.as_ptr(), ext.len(), std::ptr::null(), 0, 512, 0);
        let svg = take_str().unwrap();
        assert!(svg.starts_with("<svg"));

        plait_result_clear();
        assert_eq!(plait_result_len(), 0);

        plait_session_free(id);
        plait_session_inspect(id);
        assert!(take_str().is_err());
    }
}
