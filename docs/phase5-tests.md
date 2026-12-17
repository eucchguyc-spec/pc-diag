# Phase 5 新增測試

工作區測試由 Phase 4 的 301 項增至 340 項。以下列出本階段新增的 39 項，名稱按 cargo test 執行紀錄整理。五項鎖定驗收測試全部通過，沒有納入新增數。

## diag-ui · 15 項

- `app::tests::hot_swap_blocks_stale_self_test_and_failed_refresh_restores_days`
- `app::tests::only_failed_primary_recording_discards_live_preview`
- `charts::plot::tests::chart_preserves_missing_data_and_does_not_mix_scope_or_units`
- `charts::plot::tests::rolling_axis_and_hover_do_not_bridge_missed_ticks`
- `charts::storage::self_test_preserves_device_status_when_log_is_missing`
- `charts::surface::tests::stable_version_reuses_texture_for_all_120000_cells`
- `charts::surface::tests::texture_hit_is_row_major_and_padding_is_not_a_sector`
- `charts::tests::narrow_window_supports_live_and_completed_reports_in_both_languages`
- `charts::tests::surface_240_frames_upload_only_changed_revisions`
- `shell::tests::exports_require_a_snapshot_and_refresh_cannot_start_two_tasks`
- `shell::tests::language_and_navigation_stay_available_during_recording`
- `shell::tests::resizing_between_sidebar_and_rail_leaves_body_accessible`
- `views::tests::bilingual_views_fit_narrow_and_regular_widths`
- `views::tests::missing_modules_and_stale_selection_survive_refresh`
- `views::tests::summary_cards_dispatch_exactly_one_navigation_action`

## diag-cli · 1 項

- `tests::elevation_is_explicit_global_and_mutually_exclusive`

## diag-core · 8 項

- `controller::refresh_after_scan_keeps_event_link_and_refuses_reused_disk_number`
- `desktop::tests::blank_snapshot_directory_still_supports_export_and_compare`
- `desktop::tests::snapshot_picker_rejects_malformed_utf16_and_oversized_files`
- `preferences::oversized_config_is_rejected_by_both_loaders_without_rewriting`
- `preferences::preferences_keep_legacy_custom_settings_and_never_overwrite_bad_toml`
- `security::tests::quotes_utf16_paths_quotes_and_trailing_slashes`
- `security::tests::unit_tests_never_launch_consent_ui`
- `surface::tests::last_sector_and_map_revisions_track_only_changed_cells`

## diag-events · 4 項

- `cdata_and_insertion_labels_cannot_override_system_record_identity`
- `disk_burst_deduplicates_copies_without_losing_distinct_record_ids`
- `new_year_window_respects_single_filetime_ticks_across_offsets`
- `truncated_and_entity_bearing_xml_cannot_create_partial_evidence`

## diag-storage · 11 項

- `api::tests::changing_device_or_geometry_invalidates_a_desktop_selection`
- `checkpoint::tests::timing_files::crc_valid_impossible_measurements_discard_companion_as_a_unit`
- `checkpoint::tests::timing_files::crc_valid_partial_sector_geometry_is_rejected_even_without_companion`
- `checkpoint::tests::timing_files::larger_claimed_sector_must_fit_scanned_bytes_and_retry_ranges`
- `checkpoint::tests::timing_files::legacy_and_interrupted_pair_updates_keep_only_matched_telemetry`
- `checkpoint::tests::timing_files::maximum_aligned_capacity_roundtrips_without_rounding_the_last_sector`
- `checkpoint::timings::tests::timings_are_exact_or_unavailable_and_never_cross_snapshots`
- `reader::tests::pending_read_distinguishes_completion_timeout_and_wait_failure`
- `reader::tests::stop_during_a_pending_read_does_not_wait_for_the_device_timeout`
- `scan::cancellation::cancelled_read_discards_an_entire_partial_cell`
- `scan::cancellation::cancelled_verification_keeps_suspect_and_its_retry_evidence`

## 加強的既有測試

- `diag-session` 的 `never_report_system_target_or_the_sampler_as_contention` 加入大小寫混合的桌面版檔名。
- `diag-storage` 的 `interrupted_retry_survives_checkpoint_and_matches_uninterrupted_results` 同時驗證含磁區大小及逐格峰值的續掃，以及移除時間附檔後仍能讀取原 v1 格級。
- `diag-storage` 的 `health::tests::verify_acceptance_1` 至 `verify_acceptance_5` 仍執行原本的五組數值斷言。
