use super::*;
use NativeJumpTarget::*;

fn no_export(_: &str, _: u64, _: u64) -> Result<PathBuf, EventSliceError> {
    panic!("unexpected export")
}

#[test]
fn exact_and_default_views_are_verified_before_launch() {
    for radius in [0, 5] {
        let target = EventRecord {
            channel: "System".into(),
            record_id: 7001,
            context_radius: radius,
        };
        let launch = prepare(&target, |channel, id, context| {
            assert_eq!((channel, id, context), ("System", 7001, radius));
            Ok(r"\\?\D:\工作 區\data\tmp_views\jump_System_7001.evtx".into())
        })
        .unwrap();
        assert_eq!(launch.tool, Tool::EventViewer);
        assert_eq!(
            launch.parameters,
            r#"/l:"D:\工作 區\data\tmp_views\jump_System_7001.evtx""#
        );
        assert!(!launch.outcome.fallback_used);
        assert_eq!(launch.outcome.record_id, Some(7001));
        assert!(launch.outcome.view_path.is_some());
    }
}

#[test]
fn overwritten_and_access_denied_open_live_with_id_and_distinct_reasons() {
    let target = NativeJumpTarget::event_record("Windows PowerShell", 1234);
    for (reason, missing) in [
        (EventSliceError::NotFound, true),
        (
            EventSliceError::Windows("EvtExportLog", 0x80070005u32 as i32),
            false,
        ),
    ] {
        let launch = prepare(&target, |_, _, _| Err(reason)).unwrap();
        assert_eq!(launch.parameters, r#"/c:"Windows PowerShell""#);
        let out = launch.outcome;
        assert!(out.fallback_used && out.view_path.is_none());
        assert_eq!(out.record_missing, missing);
        assert_eq!(out.record_id, Some(1234));
        assert!(out.message.contains("#1234"));
        assert!(
            out.message
                .contains(if missing { "not found" } else { "0x80070005" })
        );
    }
    let direct = prepare(
        &EventChannel {
            channel: "System".into(),
        },
        no_export,
    )
    .unwrap();
    assert_eq!(direct.parameters, "/c:System");
    assert!(!direct.outcome.fallback_used && direct.outcome.record_id.is_none());
}

#[test]
fn invalid_targets_never_attempt_export_or_fallback() {
    for channel in ["", "System /l:other", "bad\n", "A&B", r#"System" /c:Setup"#] {
        for target in [
            NativeJumpTarget::event_record(channel, 41),
            EventChannel {
                channel: channel.into(),
            },
        ] {
            assert!(matches!(
                prepare(&target, no_export),
                Err(JumpError::InvalidChannel)
            ));
        }
    }
    for id in [
        "",
        "USB\nDEV",
        "USB\0DEV",
        "USB\\",
        "x\" /MachineName test",
        "USB /DeviceID X",
    ] {
        assert!(matches!(
            prepare(
                &DeviceProperties {
                    instance_id: id.into()
                },
                no_export
            ),
            Err(JumpError::InvalidDevice)
        ));
    }
}

#[test]
fn services_and_device_use_fixed_tools_and_preserve_ampersands() {
    let id = r"PCI\VEN_10DE&DEV_2803\4&1e1";
    let device = prepare(
        &DeviceProperties {
            instance_id: id.into(),
        },
        no_export,
    )
    .unwrap();
    assert_eq!(device.tool, Tool::Device(id.into()));
    assert_eq!(
        device.parameters,
        format!(r#"devmgr.dll,DeviceProperties_RunDLL /DeviceID "{id}""#)
    );
    let services = prepare(&ServicesConsole, no_export).unwrap();
    assert_eq!(services.tool, Tool::Services);
    assert_eq!(services.parameters, "services.msc");
}

#[test]
fn explorer_quotes_the_entire_name_after_the_comma_and_requires_an_existing_file() -> io::Result<()>
{
    let file =
        std::env::current_exe()?.with_file_name(format!("測試 & 資料 {}.DMP", std::process::id()));
    fs::File::create_new(&file)?;
    let target = FileInExplorer {
        path: file.display().to_string(),
    };
    let result = prepare(&target, no_export);
    let normalized = strip_extended_prefix(fs::canonicalize(&file)?.to_str().unwrap());
    fs::remove_file(&file)?;
    let launch = result.unwrap();
    assert_eq!(launch.tool, Tool::Explorer);
    assert_eq!(launch.parameters, format!(r#"/select,"{normalized}""#));
    assert!(matches!(
        prepare(&target, no_export),
        Err(JumpError::MissingFile)
    ));
    Ok(())
}

#[test]
fn file_hints_reject_remote_names_devices_streams_and_unrelated_files() {
    for path in [
        r"\\remote\share\dump.dmp",
        r"\\?\UNC\remote\share\Report.wer",
        r"\\.\C:\a.dmp",
        r"C:\foo.exe:bar.dmp",
        r"C:\setup.exe",
        r"C:\a.wer",
        r"..\Report.wer",
    ] {
        assert!(
            matches!(
                prepare(&FileInExplorer { path: path.into() }, no_export),
                Err(JumpError::InvalidFile)
            ),
            "{path}"
        );
    }
    assert!(diagnostic_path(Path::new(r"\\?\C:\ProgramData\WER\Report.wer")).is_ok());
}
