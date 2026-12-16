# R668 Windows acceptance follow-up (#870)

## Change envelope

| Field | Decision |
|---|---|
| Concern | R668 Windows acceptance failures on the staging CRM path, based on main 75df424 |
| Failed scenario / required capability | Preserve the selected Firefox tab, diagnose an unreadable local generation, tolerate a transient status read failure, reduce installer write stalls. |
| Natural semantic owner | Camouhost launch arguments, Bridge local admission and diagnostics, profile observation hook, Windows rescue and stage publication. |
| Current duplicate/predecessor | Forced new tab, catch-all cloud restore classification, single metadata attempt and sequential file flushes. |
| Target dependency direction | Existing UI → read-only API, Bridge → filesystem and SDK. Firefox owns SessionStore. |
| Changed public contracts | Local diagnostics distinguish local access failure. No wire protocol, cloud API or persisted identity changes. |
| Breaking change | None. Previously validated replay records must remain usable. |
| Capability lifecycle/profile impact | NONE |
| Selected profile/effective-set and current-selector disposition | Unchanged, including the release and production gates. |
| Data migration | None |
| Provider mutation | None |
| Files/mechanisms to delete | Replace the predecessor behaviours in their existing owners. No additional launcher, service, dependency or CI gate. |
| Explicit non-goals | Deployment, changing Firefox data, automatic retries of commands, bypassing signature, storage or integrity checks. |
| Positive acceptance | Reopen a three-tab session with tab two selected. Retry one transient metadata read. Complete all file flushes before publication. |
| Negative acceptance | Reject altered SDK arguments. Preserve unreadable local data. Keep denial and repeated read failures visible. Withhold publication on any I/O failure. |
| Rollback/recovery impact | Revert individual commits. Keep existing durable formats and staged recovery paths. |

## Simplification ledger

Keep the signed release admission, independent rescue, all file flushes and both tree verifications. Keep the existing observation and user-initiated retry paths. Replace the forced tab on reopen and the inaccurate error projection. Use at most four scoped readers for large sets of independent files. All readers finish before the guard is released or publication proceeds. Source checks alone cannot establish the 300-second delivery target or physical acceptance.

## Local evidence and release checks

- The changed adapter was exercised with the installed R668 engine on isolated copies of a three-tab session. The second tab stayed selected on both reopens and in a separate Windows UI Automation check. An empty session opened with a single blank page. Test a new profile and an existing profile again in the signed release.
- A Windows sharing violation on the local generation marker now reports local access failure. The test verifies unchanged bytes and a successful reopen after the handle is released. Missing workspaces still take the original lookup path.
- The CRM retries a network failure of the metadata GET once, after 500 ms. Tests cover success, repeated failure, cancellation and timeout. The original transient connection loss has no confirmed root cause.
- The installation tests cover a locked source WAL, replay of the existing rescue, a 128-file stage and same-size tampering. Measure end-to-end setup and the separate rescue, materialization and verification phases on a real update before judging R5.
- The Windows synthetic CLI test now verifies the complete ordered timing output and numeric durations. Other platforms still require empty stderr.
