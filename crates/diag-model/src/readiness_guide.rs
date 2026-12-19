//! Local reference text kept outside the snapshot and independent of verdicts.
use crate::ReadinessCheckItem;
use serde::Serialize;

#[derive(Debug, Clone, Copy, Serialize)]
pub struct ReadinessGuide {
    pub label: &'static str,
    pub spec: &'static str,
    pub causes: &'static [&'static str],
    pub check_locations: &'static [&'static str],
}
impl ReadinessCheckItem {
    pub fn guide(&self, english: bool) -> Option<ReadinessGuide> {
        let mut guide = match self.id.as_str() {
            "os" => {
                if english {
                    ReadinessGuide {
                        label: "Windows",
                        spec: "64-bit Windows client, build 19041 or newer.",
                        causes: &["32-bit architecture", "Older OS build"],
                        check_locations: &[
                            "Settings > System > About",
                            "Windows Update > Update history",
                        ],
                    }
                } else {
                    ReadinessGuide {
                        label: "作業系統",
                        spec: "64 位元 Windows 用戶端，組建 19041 或更新版本。",
                        causes: &["32 位元架構", "系統組建過舊"],
                        check_locations: &["設定 > 系統 > 關於", "Windows Update > 更新記錄"],
                    }
                }
            }
            "firmware_gpt" => {
                if english {
                    ReadinessGuide {
                        label: "Firmware / OS disk",
                        spec: "UEFI boot and GPT partition style on the Windows disk.",
                        causes: &["Legacy / CSM boot", "MBR partition style"],
                        check_locations: &[
                            "msinfo32 > BIOS Mode",
                            "Disk Management > Disk properties > Volumes",
                        ],
                    }
                } else {
                    ReadinessGuide {
                        label: "啟動模式與磁碟",
                        spec: "UEFI 啟動且 Windows 所在磁碟採用 GPT。",
                        causes: &["Legacy / CSM 啟動", "MBR 分割區樣式"],
                        check_locations: &["msinfo32 > BIOS 模式", "磁碟管理 > 磁碟內容 > 磁碟區"],
                    }
                }
            }
            "secure_boot" => {
                if english {
                    ReadinessGuide {
                        label: "Secure Boot",
                        spec: "UEFI Secure Boot is active.",
                        causes: &["CSM boot", "Platform keys not enrolled"],
                        check_locations: &[
                            "msinfo32 > Secure Boot State",
                            "UEFI > Security > Secure Boot",
                        ],
                    }
                } else {
                    ReadinessGuide {
                        label: "安全開機",
                        spec: "UEFI 安全開機有效狀態為啟用。",
                        causes: &["CSM 模式", "平台金鑰未註冊"],
                        check_locations: &[
                            "msinfo32 > 安全開機狀態",
                            "UEFI > Security > Secure Boot",
                        ],
                    }
                }
            }
            "tpm" => {
                if english {
                    ReadinessGuide {
                        label: "TPM 2.0",
                        spec: "TPM 2.0 reported and a TBS 2.0 context available.",
                        causes: &["TPM 1.2", "Firmware TPM disabled"],
                        check_locations: &[
                            "tpm.msc > Specification Version",
                            "UEFI > Security > Intel PTT / AMD fTPM",
                        ],
                    }
                } else {
                    ReadinessGuide {
                        label: "信賴平台模組 / TPM 2.0",
                        spec: "TPM 版本 2.0，TBS 可建立 2.0 工作階段。",
                        causes: &["TPM 1.2", "韌體 TPM 停用"],
                        check_locations: &[
                            "tpm.msc > 規格版本",
                            "UEFI > Security > Intel PTT / AMD fTPM",
                        ],
                    }
                }
            }
            "hvci" => {
                if english {
                    ReadinessGuide {
                        label: "HVCI / VBS",
                        spec: "HVCI is a separate security service that uses VBS.",
                        causes: &[
                            "Core isolation settings",
                            "Boot configuration or managed policy",
                        ],
                        check_locations: &[
                            "Windows Security > Core isolation > Memory integrity",
                            "msinfo32 > Virtualization-based security",
                        ],
                    }
                } else {
                    ReadinessGuide {
                        label: "記憶體完整性 / HVCI",
                        spec: "HVCI 是使用 VBS 的獨立安全服務。",
                        causes: &["核心隔離設定", "開機設定或受管理原則"],
                        check_locations: &[
                            "Windows 安全性 > 核心隔離 > 記憶體完整性",
                            "msinfo32 > 虛擬化型安全性",
                        ],
                    }
                }
            }
            "dse" => {
                if english {
                    ReadinessGuide {
                        label: "Driver signature enforcement",
                        spec: "Kernel code integrity enforcement is enabled.",
                        causes: &["Boot integrity settings", "Special startup mode"],
                        check_locations: &[
                            "Admin CMD > bcdedit /enum > nointegritychecks",
                            "Event Viewer > CodeIntegrity > Operational",
                        ],
                    }
                } else {
                    ReadinessGuide {
                        label: "核心簽章驗證",
                        spec: "核心程式碼完整性驗證啟用。",
                        causes: &["啟動完整性檢查設定", "特殊啟動模式"],
                        check_locations: &[
                            "系統管理員 CMD > bcdedit /enum > nointegritychecks",
                            "事件檢視器 > CodeIntegrity > Operational",
                        ],
                    }
                }
            }
            "test_signing" => {
                if english {
                    ReadinessGuide {
                        label: "Test signing",
                        spec: "The test-signing bit is clear.",
                        causes: &["Test signing boot option", "Driver test environment"],
                        check_locations: &[
                            "Admin CMD > bcdedit /enum > testsigning",
                            "Event Viewer > CodeIntegrity > Operational",
                        ],
                    }
                } else {
                    ReadinessGuide {
                        label: "測試簽章",
                        spec: "核心程式碼完整性測試簽章旗標為零。",
                        causes: &["測試簽章啟動選項", "驅動程式測試環境"],
                        check_locations: &[
                            "系統管理員 CMD > bcdedit /enum > testsigning",
                            "事件檢視器 > CodeIntegrity > Operational",
                        ],
                    }
                }
            }
            "kernel_debug" => {
                if english {
                    ReadinessGuide {
                        label: "Kernel debugging",
                        spec: "Kernel debugger and integrity debug flags are both clear.",
                        causes: &["Debug boot entry", "Kernel debugging session"],
                        check_locations: &[
                            "Admin CMD > bcdedit /enum > debug",
                            "System Configuration > Boot > Advanced options",
                        ],
                    }
                } else {
                    ReadinessGuide {
                        label: "核心偵錯",
                        spec: "核心偵錯與程式碼完整性偵錯旗標均為零。",
                        causes: &["偵錯啟動設定", "核心偵錯工作階段"],
                        check_locations: &[
                            "系統管理員 CMD > bcdedit /enum > debug",
                            "系統設定 > 開機 > 進階選項",
                        ],
                    }
                }
            }
            "dma" => {
                if english {
                    ReadinessGuide {
                        label: "DMA Guard policy",
                        spec: "Windows DMA Guard policy. Hardware IOMMU capability requires separate verification.",
                        causes: &["Firmware IOMMU support", "OS support"],
                        check_locations: &[
                            "msinfo32 > Kernel DMA Protection",
                            "UEFI > VT-d / IOMMU",
                        ],
                    }
                } else {
                    ReadinessGuide {
                        label: "DMA Guard 原則",
                        spec: "Windows DMA Guard 原則狀態。IOMMU 硬件能力須另行核對。",
                        causes: &["韌體 IOMMU 功能", "系統支援狀態"],
                        check_locations: &["msinfo32 > 核心 DMA 保護", "UEFI > VT-d / IOMMU"],
                    }
                }
            }
            "vanguard" => {
                if english {
                    ReadinessGuide {
                        label: "Vanguard services",
                        spec: "VALORANT requires Vanguard. A service snapshot cannot verify game launch or attribute a driver conflict.",
                        causes: &["Disabled start type", "Partial service installation"],
                        check_locations: &["services.msc > vgc > Startup type", "sc.exe query vgk"],
                    }
                } else {
                    ReadinessGuide {
                        label: "Vanguard 服務",
                        spec: "VALORANT 需要 Vanguard。單次服務快照無法確認遊戲能否進入主選單或判定驅動衝突。",
                        causes: &["服務啟動類型停用", "安裝記錄不完整"],
                        check_locations: &["services.msc > vgc > 啟動類型", "sc.exe query vgk"],
                    }
                }
            }
            _ => return None,
        };
        // Query failures have different causes from a measured disabled feature.
        if self.status == crate::ReadinessStatus::Warn
            && (self.observed_value.contains("Unavailable")
                || self.observed_value.contains("Unsupported"))
        {
            (guide.spec, guide.causes) = if english {
                (
                    "The native query did not return a verifiable state.",
                    &[
                        "Insufficient query access",
                        "API or provider unavailable",
                        "Incomplete response",
                    ][..],
                )
            } else {
                (
                    "原生查詢未取得可確認的狀態。",
                    &["查詢權限不足", "介面或提供者無法使用", "回傳資料不完整"][..],
                )
            };
        }
        Some(guide)
    }
}

impl crate::ValorantReadinessReport {
    pub fn guide_for(&self, item: &ReadinessCheckItem, english: bool) -> Option<ReadinessGuide> {
        let mut g = item.guide(english)?;
        if item.id == "vanguard" {
            use crate::VanguardCondition::*;
            match self.vanguard_services.condition() {
                NotInstalled | Incomplete => {
                    g.causes = if english {
                        &[
                            "Vanguard missing or incompletely installed",
                            "Service registration missing",
                        ]
                    } else {
                        &["Vanguard 未安裝或安裝不完整", "缺少服務登記"]
                    };
                    g.check_locations = if english {
                        &[
                            "Riot Client > VALORANT",
                            "Windows Settings > Installed apps > Riot Vanguard",
                        ]
                    } else {
                        &[
                            "Riot Client > VALORANT",
                            "Windows 設定 > 已安裝的應用程式 > Riot Vanguard",
                        ]
                    };
                }
                Stopped | Transitioning | Paused => {
                    g.causes = if english {
                        &[
                            "On-demand or changing service state",
                            "A service may have stopped unexpectedly",
                        ]
                    } else {
                        &["按需啟動或服務狀態轉換中", "服務可能意外停止"]
                    };
                    g.check_locations = &[
                        "sc.exe query vgk / sc.exe query vgc",
                        "Event Viewer > System > Service Control Manager",
                    ];
                }
                Disabled | Unknown | Running => {}
            }
        }
        if item.id != "hvci" {
            return Some(g);
        }
        use crate::HvciState::*;
        let Some(h) = &self.hvci else { return Some(g) };
        match h.state {
            OffBySetting => {
                if english {
                    g.spec = "The configuration is off and no runtime source reports active HVCI.";
                    g.causes = &["Core isolation setting", "Device Guard policy"];
                } else {
                    g.spec = "設定要求關閉 HVCI，運行狀態亦未啟用。";
                    g.causes = &["核心隔離開關", "Device Guard 原則設定"];
                }
            }
            ConfiguredNotRunning => {
                if english {
                    g.spec = "An enable setting exists but HVCI is inactive.";
                    g.causes = &[
                        "Restart pending",
                        "Boot requirements or driver compatibility",
                    ];
                    g.check_locations = &[
                        "Windows Security > Core isolation > Incompatible drivers",
                        "Event Viewer > CodeIntegrity > Operational",
                    ];
                } else {
                    g.spec = "設定要求開啟 HVCI，執行狀態未啟用。";
                    g.causes = &["待重新啟動", "開機條件或驅動相容性"];
                    g.check_locations = &[
                        "Windows 安全性 > 核心隔離 > 不相容的驅動程式",
                        "事件檢視器 > CodeIntegrity > Operational",
                    ];
                }
            }
            ConflictingEvidence | AuditMode => {
                if english {
                    g.spec = "HVCI enforcement cannot be confirmed from these readings.";
                    g.causes = &["Conflicting state reports", "Audit or boot policy"];
                } else {
                    g.spec = "現有讀值未能確認 HVCI 強制執行狀態。";
                    g.causes = &["狀態來源不一致", "稽核或啟動原則"];
                }
            }
            Running | Off | Unknown => {}
        }
        Some(g)
    }
}

#[test]
fn every_readiness_rule_has_two_localized_technical_references() {
    for id in [
        "os",
        "firmware_gpt",
        "secure_boot",
        "tpm",
        "hvci",
        "dse",
        "test_signing",
        "kernel_debug",
        "dma",
        "vanguard",
    ] {
        for english in [true, false] {
            let item = ReadinessCheckItem {
                id: id.into(),
                ..Default::default()
            };
            let g = item.guide(english).unwrap();
            assert!(g.causes.len() >= 2 && g.check_locations.len() >= 2);
            for phrase in [g.label, g.spec]
                .into_iter()
                .chain(g.causes.iter().copied())
                .chain(g.check_locations.iter().copied())
            {
                assert!(!phrase.is_empty());
                for banned in [
                    "請您",
                    "您可以",
                    "這可能是因為",
                    "建議您",
                    "如果問題仍然存在",
                    "please try",
                    "you may want to",
                    "we recommend",
                    "you should consider",
                ] {
                    assert!(!phrase.to_lowercase().contains(banned));
                }
            }
        }
    }
}

#[test]
fn unreadable_layout_uses_query_failure_guidance() {
    let item = ReadinessCheckItem {
        id: "firmware_gpt".into(),
        status: crate::ReadinessStatus::Warn,
        observed_value: "UEFI / Unavailable CreateFileW(disk) 0x80070005".into(),
        ..Default::default()
    };
    for en in [true, false] {
        let g = item.guide(en).unwrap();
        assert!(g.causes.iter().all(|s| !s.contains("MBR")));
        assert!(!g.check_locations.is_empty());
    }
}
