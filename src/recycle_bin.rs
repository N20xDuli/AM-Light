//! Moves files and folders to the Windows Recycle Bin, never deleting them for good.

#[cfg(target_os = "windows")]
mod imp {
    use std::path::Path;
    use windows::core::{implement, Ref, HRESULT, PCWSTR};
    use windows::Win32::Foundation::E_ABORT;
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, COINIT_APARTMENTTHREADED,
        COINIT_DISABLE_OLE1DDE,
    };
    use windows::Win32::UI::Shell::{
        FileOperation, IFileOperation, IFileOperationProgressSink, IFileOperationProgressSink_Impl,
        IShellItem, SHCreateItemFromParsingName, FOFX_EARLYFAILURE, FOFX_RECYCLEONDELETE,
        FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT,
        TSF_DELETE_RECYCLE_IF_POSSIBLE,
    };

    /// Stops the operation when the shell would delete the item outright, for example on a
    /// network share or a drive without a Recycle Bin.
    #[implement(IFileOperationProgressSink)]
    struct RecycleOnly;

    #[allow(non_snake_case)]
    impl IFileOperationProgressSink_Impl for RecycleOnly_Impl {
        fn PreDeleteItem(&self, flags: u32, _: Ref<IShellItem>) -> windows::core::Result<()> {
            if flags & TSF_DELETE_RECYCLE_IF_POSSIBLE.0 as u32 == 0 {
                return Err(E_ABORT.into());
            }
            Ok(())
        }
        fn StartOperations(&self) -> windows::core::Result<()> {
            Ok(())
        }
        fn FinishOperations(&self, _: HRESULT) -> windows::core::Result<()> {
            Ok(())
        }
        fn PreRenameItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR) -> windows::core::Result<()> {
            Ok(())
        }
        fn PostRenameItem(
            &self,
            _: u32,
            _: Ref<IShellItem>,
            _: &PCWSTR,
            _: HRESULT,
            _: Ref<IShellItem>,
        ) -> windows::core::Result<()> {
            Ok(())
        }
        fn PreMoveItem(
            &self,
            _: u32,
            _: Ref<IShellItem>,
            _: Ref<IShellItem>,
            _: &PCWSTR,
        ) -> windows::core::Result<()> {
            Ok(())
        }
        fn PostMoveItem(
            &self,
            _: u32,
            _: Ref<IShellItem>,
            _: Ref<IShellItem>,
            _: &PCWSTR,
            _: HRESULT,
            _: Ref<IShellItem>,
        ) -> windows::core::Result<()> {
            Ok(())
        }
        fn PreCopyItem(
            &self,
            _: u32,
            _: Ref<IShellItem>,
            _: Ref<IShellItem>,
            _: &PCWSTR,
        ) -> windows::core::Result<()> {
            Ok(())
        }
        fn PostCopyItem(
            &self,
            _: u32,
            _: Ref<IShellItem>,
            _: Ref<IShellItem>,
            _: &PCWSTR,
            _: HRESULT,
            _: Ref<IShellItem>,
        ) -> windows::core::Result<()> {
            Ok(())
        }
        fn PostDeleteItem(
            &self,
            _: u32,
            _: Ref<IShellItem>,
            _: HRESULT,
            _: Ref<IShellItem>,
        ) -> windows::core::Result<()> {
            Ok(())
        }
        fn PreNewItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR) -> windows::core::Result<()> {
            Ok(())
        }
        fn PostNewItem(
            &self,
            _: u32,
            _: Ref<IShellItem>,
            _: &PCWSTR,
            _: &PCWSTR,
            _: u32,
            _: HRESULT,
            _: Ref<IShellItem>,
        ) -> windows::core::Result<()> {
            Ok(())
        }
        fn UpdateProgress(&self, _: u32, _: u32) -> windows::core::Result<()> {
            Ok(())
        }
        fn ResetTimer(&self) -> windows::core::Result<()> {
            Ok(())
        }
        fn PauseTimer(&self) -> windows::core::Result<()> {
            Ok(())
        }
        fn ResumeTimer(&self) -> windows::core::Result<()> {
            Ok(())
        }
    }

    pub fn recycle(path: &Path) -> Result<(), String> {
        const FAILED: &str = "无法移到回收站，文件未删除";
        let wide: Vec<u16> = super::shell_path(path).encode_utf16().chain([0]).collect();
        unsafe {
            let com = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
            let result = (|| -> windows::core::Result<bool> {
                let item: IShellItem = SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None)?;
                let op: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)?;
                op.SetOperationFlags(
                    FOF_ALLOWUNDO
                        | FOF_NOCONFIRMATION
                        | FOF_NOERRORUI
                        | FOF_SILENT
                        | FOFX_EARLYFAILURE
                        | FOFX_RECYCLEONDELETE,
                )?;
                let sink: IFileOperationProgressSink = RecycleOnly.into();
                op.DeleteItem(&item, &sink)?;
                op.PerformOperations()?;
                Ok(!op.GetAnyOperationsAborted()?.as_bool())
            })();
            if com.is_ok() {
                CoUninitialize();
            }
            match result {
                Ok(true) if !path.exists() => Ok(()),
                Ok(_) => Err(FAILED.to_string()),
                Err(e) => {
                    crate::logger::warn("downloads", &format!("recycle failed: {e}"));
                    Err(FAILED.to_string())
                }
            }
        }
    }
}

/// The shell does not accept the `\\?\` form that `fs::canonicalize` returns.
#[cfg(target_os = "windows")]
fn shell_path(path: &std::path::Path) -> String {
    let raw = path.to_string_lossy();
    if let Some(unc) = raw.strip_prefix(r"\\?\UNC\") {
        return format!(r"\\{unc}");
    }
    raw.strip_prefix(r"\\?\").unwrap_or(&raw).to_string()
}

#[cfg(target_os = "windows")]
pub use imp::recycle;

#[cfg(not(target_os = "windows"))]
pub fn recycle(_: &std::path::Path) -> Result<(), String> {
    Err("仅支持 Windows 平台".to_string())
}

#[cfg(all(test, target_os = "windows"))]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn shell_path_drops_the_verbatim_prefix() {
        assert_eq!(shell_path(Path::new(r"\\?\C:\Music\a.m4p")), r"C:\Music\a.m4p");
        assert_eq!(shell_path(Path::new(r"\\?\UNC\nas\m\a.m4p")), r"\\nas\m\a.m4p");
        assert_eq!(shell_path(Path::new(r"D:\a.m4p")), r"D:\a.m4p");
    }

    /// Puts a file in the real Recycle Bin, so it only runs when asked for by name.
    #[test]
    #[ignore = "writes to the real Recycle Bin"]
    fn recycle_moves_a_temp_file_out_of_its_folder() {
        let path = std::env::temp_dir().join(format!("am-light-recycle-{}.m4a", std::process::id()));
        std::fs::write(&path, b"am-light recycle test").unwrap();
        let full = std::fs::canonicalize(&path).unwrap();
        assert_eq!(recycle(&full), Ok(()));
        assert!(!path.exists());
        assert!(recycle(&full).is_err());
    }
}
