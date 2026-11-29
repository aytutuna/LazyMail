use std::path::PathBuf;

use lazymail_ai::{
    backend_report, usable_hardware, Builtin, Engine, Hardware, Message, Request, Role,
};

use crate::Failure;

/// Loads a model into the built-in engine and says where ggml found its backends. CI runs this
/// from the published folder to see that the libraries beside the program are the ones in use.
pub fn engine_check(model: PathBuf, cpu_only: bool) -> Result<(), Failure> {
    let report = backend_report()?;
    println!(
        "program folder: {}",
        std::env::current_exe()?.parent().unwrap().display()
    );
    match &report.from {
        Some(dir) => println!("backends from: {}", dir.display()),
        None => println!("backends from: built in"),
    }
    for b in &report.backends {
        println!("backend: {b}");
    }
    for d in &report.devices {
        println!("device: {d}");
    }
    #[cfg(windows)]
    for m in ggml_modules() {
        println!("module: {m}");
    }

    let mut hardware: Hardware = usable_hardware();
    if cpu_only {
        hardware.gpu = lazymail_ai::Gpu::None;
    }
    let engine = Builtin::load(&model, "check", &hardware, 512)?;
    println!("on gpu: {}", engine.runs_on_gpu());
    let request = Request {
        system: "Answer briefly.".into(),
        messages: vec![Message {
            role: Role::User,
            text: "Once upon a time".into(),
        }],
        schema: None,
        max_output_tokens: 8,
        task: "check".into(),
    };
    let rt = tokio::runtime::Builder::new_current_thread().build()?;
    let answer = rt.block_on(engine.complete(&request, None))?;
    println!("answer: {}", answer.text.trim());
    if answer.text.trim().is_empty() {
        return Err("the model wrote nothing".into());
    }
    Ok(())
}

/// The ggml and llama libraries this process has loaded, as the system reports them.
#[cfg(windows)]
fn ggml_modules() -> Vec<String> {
    use windows::Win32::Foundation::HMODULE;
    use windows::Win32::System::LibraryLoader::GetModuleFileNameW;
    use windows::Win32::System::ProcessStatus::K32EnumProcessModules;
    use windows::Win32::System::Threading::GetCurrentProcess;

    let mut modules = vec![HMODULE::default(); 1024];
    let mut needed = 0u32;
    let size = (modules.len() * std::mem::size_of::<HMODULE>()) as u32;
    let ok = unsafe {
        K32EnumProcessModules(GetCurrentProcess(), modules.as_mut_ptr(), size, &mut needed)
    };
    if !ok.as_bool() {
        return Vec::new();
    }
    let count = (needed as usize / std::mem::size_of::<HMODULE>()).min(modules.len());
    let mut found = Vec::new();
    for module in &modules[..count] {
        let mut name = [0u16; 1024];
        let len = unsafe { GetModuleFileNameW(Some(*module), &mut name) } as usize;
        let path = String::from_utf16_lossy(&name[..len]);
        let file = path.rsplit('\\').next().unwrap_or("").to_lowercase();
        if file.starts_with("ggml") || file.starts_with("llama") {
            found.push(path);
        }
    }
    found
}
