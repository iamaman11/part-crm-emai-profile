# D1 Standard Operator: extracted from the exact workflow run block.
import ast
from pathlib import Path
workflow_source = Path('.github/workflows/d1-operator.yml').read_text(encoding='utf-8')
operator_source = Path('scripts/d1-standard-operator.py').read_text(encoding='utf-8')
intent_source = Path('scripts/d1-standard-operator-intent.py').read_text(encoding='utf-8')
source = workflow_source + '\n' + intent_source + '\n' + operator_source
forbidden = (
    'secrets.' + 'CLOUDFLARE_API_TOKEN',
    'secrets.' + 'CLOUDFLARE_OBSERVE_API_TOKEN',
    'wrang' + 'ler ',
    'd1 migrations ' + 'apply',
    'd1 ' + 'create',
    'd1 ' + 'delete',
    'd1 time-travel ' + 'restore',
    '0027_' + 'pas2_payload_fingerprint_expand.sql',
    '0031_' + 'device_binding_governance.sql',
    '0032_' + 'pas2_payload_fingerprint_contract.sql',
    'FRESH' + 'NESS = ',
    '--freshness-' + 'seconds',
    '--recovery-' + 'strategy',
    'NOOP_' + 'RETRY',
)
for value in forbidden:
    assert value not in source, f'D1 operator acquired forbidden policy/effect surface: {value}'
trigger = source.split('\npermissions:', 1)[0]
dispatch = trigger.split('\n  workflow_dispatch:', 1)[1]
assert 'inputs:' not in dispatch, 'D1 operator must remain zero-input in GitHub UI'
assert source.count('/dispatches') == 3, 'D1 operator dispatch surface drifted from exactly three natural-owner transitions'
assert ('D1_TRANSACTION_' + 'AUTHORIZATION_V1') not in source, 'ordinary D1 authorization must not require public target IDs'
assert 'd1-transaction-authorization' in source
assert 'd1-transaction-verify' in source
assert 'd1-executor-admission-' in source
assert '--authorization-rejection-kind' in source
assert 'd1-execution-control' in source and 'inspect-receipt' in source and 'verify-post-state' in source
assert 'D1_OPERATOR_OUTCOME_V1' in source and 'd1-operator-outcome' in source
assert 'REFRESH_REQUIRED' in source
artifact_name = 'd1-operator-outcome-' + '$' + '{{ github.run_id }}-' + '$' + '{{ github.run_attempt }}'
assert artifact_name in source
assert 'd1-executor-inputs-' in source
assert 'd1-execution-receipt-' in source and 'd1-migration-evidence-' in source
assert 'scripts/d1-prepare.py' in source and 'operator-input' in source
assert 'transaction_policy' in source and 'observation_freshness_max_age_seconds' in source
assert "'database-inventory.json'" in source, 'standard operator must consume canonical D1 database inventory evidence'
assert 'class TypedStop' in source and 'typed_owner_diagnostic' in source
assert ('EXECUTOR_' + 'DISPATCHED') not in source, 'operator must reconcile terminal executor evidence instead of stopping after dispatch'
for terminal in ('COMPLETED', 'RECOVERY_REQUIRED', 'FAILED_NO_EFFECT'):
    assert terminal in source, f'operator terminal reconciliation missing {terminal}'
for outcome in ('PREPARE_BLOCKED', 'STALE_OBSERVATION', 'SOURCE_TREE_TRANSACTION_DRIFT', 'TARGET_PRESTATE_DRIFT'):
    assert outcome in source, f'D1 operator typed cause transport missing {outcome}'
assert "summary.get('status') == 'PREPARE_BLOCKED'" in source, 'observer PREPARE_BLOCKED must remain typed'
observed_noop = "observed_planned = observed['planned_migrations']"
prepare_dispatch = 'candidate = dispatch_' + 'prepare_and_wait(observed)'
barrier_marker = '# PREPARED_PREDECESSOR_REQUIRES_' + 'EXPLICIT_REFRESH'
assert observed_noop in source, 'fresh PREPARE_READY empty-plan disposition must be explicit'
assert source.index(observed_noop) < source.index(prepare_dispatch), 'fresh empty plan must stop before canonical Prepare transaction rendering'
assert source.count(prepare_dispatch) == 1, 'one operator invocation may mint at most one fresh Prepare transaction'
assert source.count(barrier_marker) == 2, 'executor and stale/source-drift predecessor origins must both terminate behind explicit refresh barrier'
assert "if APPLY_COMMENT_ID:" in source, 'ordinary authorization requires exact routed owner intent'
assert 'requested_refresh != predecessor_transaction_id' in source, 'refresh intent must bind exact predecessor TransactionId'
assert 'D1_OPERATOR_STATE=REFRESH_REQUIRED' in source, 'ordinary blocked predecessor must emit terminal REFRESH_REQUIRED'
assert '- name: Resolve one-shot OWNER refresh or apply intent' in source
assert 'CURRENT_OPERATOR_RUN_ID' in source and 'D1 operator comment transport / issue_comment /' in source
assert "text == '/d1 apply'" in source and 'D1_APPLY_COMMENT_ID' in source
assert "text == '/d1 refresh'" in source and 'D1_SHORT_REFRESH_COMMENT_ID' in source
assert 'REFRESH_STALE_TRANSACTION_ID' in source, 'predecessor refresh intent must be derived from durable OWNER transport'
assert "reason in {'STALE_OBSERVATION', 'SOURCE_TREE_TRANSACTION_DRIFT'}" in source, 'stale and source/tree drift must both become refresh barriers'
assert 'executor_epoch > prepare_epoch' in operator_source, 'an Executor attempt after Prepare must become a refresh barrier rather than mint a successor automatically'
assert "and run.get('head_sha') == SOURCE" not in source.split('def resolve_transaction_state():', 1)[1].split('def wait_for_dispatched_run', 1)[0], 'predecessor resolution must survive protected-main source changes'
assert "'transaction_id': tx['transaction_id']" in source, 'typed authorization must bind exact prepared transaction identity'
assert "'planned_migrations': planned" in source and "'preflight_ref': preflight_ref" in source, 'fresh observation must transport typed no-op evidence'
forbidden_rejected_index = 'latest = rejected' + '[0]'
assert forbidden_rejected_index not in source, 'authorization rejection-set policy must not live in workflow ordering'
assert ('def validate_' + 'transaction(') not in source, 'operator must not duplicate typed transaction-integrity policy'
assert ('def validate_' + 'post_state(') not in source, 'operator must not duplicate typed post-state policy'
assert ('def reconstruct_executor_' + 'manifests(') not in source, 'operator must consume immutable Prepare inputs instead of reconstructing executor manifests'
for path in ('scripts/d1-standard-operator-contract.py',
             'scripts/d1-standard-operator-intent.py',
             'scripts/d1-standard-operator.py'):
    ast.parse(Path(path).read_text(encoding='utf-8'), filename=path)

# Execute the actual caller functions; string-presence checks cannot prove transport.
import hashlib, io, json, re, tarfile, tempfile, time
operator = ast.parse(operator_source)
selected = {'TypedStop', 'latest_executor_epoch', 'transaction_artifact',
            'resolve_transaction_state', 'extract_target_manifest', 'build_prepare_payload',
            'collect_observation', 'fresh_observation', 'valid_authorizations',
            'invalid_authorization_reference', 'valid_short_refresh_intent'}
definitions = [node for node in operator.body
               if isinstance(node, (ast.FunctionDef, ast.ClassDef)) and node.name in selected]
assert len(definitions) == len(selected)
bindings = dict(Path=Path, hashlib=hashlib, json=json, re=re, tarfile=tarfile,
                tempfile=tempfile, time=time, SOURCE='a' * 40, REPO='owner/repository',
                PREPARE_WORKFLOW='prepare', EXECUTOR_WORKFLOW='executor', OPSCTL='offline-owner')
exec(compile(ast.Module(body=definitions, type_ignores=[]), 'actual-d1-operator', 'exec'), bindings)
transaction_id = 'b' * 64
run = {'id': 7, 'run_attempt': 1, 'head_sha': 'c' * 40, 'created_at': 10,
       'event': 'workflow_dispatch', 'status': 'completed', 'conclusion': 'success'}
artifact = {'name': 'd1-transaction-catalog-7-1', 'expired': False}
fixture_artifacts = []
fixture_executors = []
calls = []
reason = ['SOURCE_TREE_TRANSACTION_DRIFT']
bindings['epoch'] = int
bindings['workflow_runs'] = lambda workflow, *args: [run] if workflow == 'prepare' else fixture_executors
bindings['artifacts'] = lambda run_id: fixture_artifacts
bindings['executor_input_artifact'] = lambda *args: {'name': 'sealed-inputs'}
def download_fixture(run_id, name, directory):
    Path(directory, 'transaction.json').write_text(json.dumps({'transaction_id': transaction_id}), encoding='utf-8')
    return True
bindings['download'] = download_fixture
def verification_fixture(path, now):
    calls.append('verify')
    raise bindings['TypedStop'](None, 'native source drift',
                                owner_diagnostic={'reason_code': reason[0]})
bindings['verify_transaction'] = verification_fixture
def must_stop(action, expected):
    try:
        action()
    except SystemExit as error:
        assert expected in str(error), (expected, str(error))
    else:
        raise AssertionError('actual operator unexpectedly accepted: ' + expected)
resolve = bindings['resolve_transaction_state']
# No immutable transaction remains: an old workflow success is provenance, not live state.
assert resolve() == {'fresh': None, 'barrier': None}
fixture_artifacts[:] = [dict(artifact, expired=True)]
assert resolve() == {'fresh': None, 'barrier': None}
# Missing current-source or ambiguous retained evidence must still fail closed.
run['head_sha'] = bindings['SOURCE']
fixture_artifacts[:] = []
must_stop(resolve, 'missing/ambiguous transaction artifact')
fixture_artifacts[:] = [dict(artifact, expired=True)]
must_stop(resolve, 'missing/ambiguous transaction artifact')
run['head_sha'] = None
fixture_artifacts[:] = []
must_stop(resolve, 'missing/ambiguous transaction artifact')
run['head_sha'] = 'c' * 40
fixture_artifacts[:] = [{'name': 'unrelated-retained-evidence', 'expired': False}]
must_stop(resolve, 'missing/ambiguous transaction artifact')
fixture_artifacts[:] = [artifact, dict(artifact)]
must_stop(resolve, 'missing/ambiguous transaction artifact')
# A retained predecessor from another source still reaches its typed refresh barrier.
fixture_artifacts[:] = [artifact]
state = resolve()
assert state['fresh'] is None and state['barrier']['barrier_cause'] == 'SOURCE_TREE_TRANSACTION_DRIFT'
assert state['barrier']['transaction']['transaction_id'] == transaction_id and calls == ['verify']
run['head_sha'] = bindings['SOURCE']
reason[0] = 'STALE_OBSERVATION'
state = resolve()
assert state['barrier']['barrier_cause'] == 'STALE_OBSERVATION' and calls == ['verify', 'verify']
fixture_executors[:] = [{'event': 'workflow_dispatch', 'path': '.github/workflows/d1-migration-executor.yml', 'created_at': 11}]
state = resolve()
assert state['barrier']['barrier_cause'] == 'EXECUTOR_ATTEMPT_AFTER_PREPARE' and calls == ['verify', 'verify']

with tempfile.TemporaryDirectory(prefix='operator-transport-proof-') as temporary:
    root = Path(temporary)
    manifest_raw = json.dumps({'schema_contract': {
        'database_component': 'catalog', 'target_schema_revision': 'current.sql'}}).encode()
    release_source = [bindings['SOURCE']]
    corrupt_archive = [False]
    observed_plan = {'component': 'catalog', 'target_revision': 'current.sql'}
    (root / 'target-release-set-id.txt').write_text('immutable-release', encoding='utf-8')
    observed = {'directory': root, 'run': {'id': 1}, 'attempt': 1, 'job_id': 2, 'artifact_id': 3}
    bindings['current_tree'] = lambda: 'd' * 40
    def prepare_fixture():
        (root / 'prepare.json').write_text(json.dumps({'status': 'PREPARE_READY', 'plan': observed_plan}), encoding='utf-8')
    def shell_fixture(args, **kwargs):
        if args[:3] == ['gh', 'release', 'download']:
            destination = Path(args[args.index('--dir') + 1])
            archive = destination / 'control-plane.tar'
            with tarfile.open(archive, 'w') as handle:
                member = tarfile.TarInfo('release-manifest.json')
                member.size = len(manifest_raw)
                handle.addfile(member, io.BytesIO(manifest_raw))
            component = {'artifact_sha256': hashlib.sha256(archive.read_bytes()).hexdigest(),
                         'component_manifest_sha256': hashlib.sha256(manifest_raw).hexdigest()}
            if corrupt_archive[0]:
                component['artifact_sha256'] = '0' * 64
            (destination / 'release-set.json').write_text(json.dumps({
                'schema_version': 3, 'release_set_id': 'immutable-release',
                'source': {'repository': bindings['REPO'], 'commit_sha': release_source[0], 'accepted_main': True},
                'components': {'control_plane': component}}), encoding='utf-8')
        else:
            assert args[:3] == ['python', 'scripts/d1-prepare.py', 'operator-input']
            assert Path(args[args.index('--release-manifest') + 1]).read_bytes() == manifest_raw
            projection = {'command': 'd1 operator-input', 'mode': 'read-only',
                          'inputs': dict(component='catalog', source_sha=bindings['SOURCE'])}
            Path(args[args.index('--output') + 1]).write_text(json.dumps(projection), encoding='utf-8')
    bindings['shell'] = shell_fixture
    prepare_fixture()
    assert bindings['build_prepare_payload'](observed)['inputs']['source_sha'] == bindings['SOURCE']
    observed_plan.update(target_revision='separate-contract.sql', desired_target_revision='current.sql')
    prepare_fixture()
    assert bindings['build_prepare_payload'](observed)['inputs']['component'] == 'catalog'
    assert observed_plan['target_revision'] == 'separate-contract.sql'
    observed_plan['desired_target_revision'] = 'other.sql'
    prepare_fixture()
    must_stop(lambda: bindings['build_prepare_payload'](observed), 'component/revision')
    observed_plan['desired_target_revision'] = 'current.sql'
    prepare_fixture()
    release_source[0] = 'e' * 40
    must_stop(lambda: bindings['build_prepare_payload'](observed), 'exact accepted main')
    release_source[0] = bindings['SOURCE']
    corrupt_archive[0] = True
    must_stop(lambda: bindings['build_prepare_payload'](observed), 'archive digest mismatch')
print('Actual operator discovery and ordinary/staged manifest transport: positive and negative proof PASS')
# Post-state facts must reach native receipt verification even when old code no longer
# supports the new schema. New migration preparation still consumes the blocked verdict.
bindings['OBSERVE_WORKFLOW'] = 'observer'
bindings['api_post'] = lambda *args: None
bindings['wait_for_dispatched_run'] = lambda *args: {'id': 1, 'run_attempt': 1}
bindings['artifact_exact'] = lambda *args: {'id': 2}
bindings['gh_json'] = lambda *args: {'jobs': [{'id': 3,
    'name': 'Isolated D1 target hosted observation and preflight', 'conclusion': 'success'}]}
gate = {'reason_code': 'OLD_RUNTIME_OUTSIDE_WINDOW'}
def blocked_observation_fixture(run_id, name, directory):
    files = {'database-inventory.json': {}, 'runtime-context.json': {},
             'provider-observation.json': {'provider_observation_input': {'remote_migrations': ['current.sql']}},
             'prepare.json': {'status': 'PREPARE_BLOCKED', 'gate_results': [gate]},
             'summary.json': {'source_sha': bindings['SOURCE'], 'status': 'PREPARE_BLOCKED', 'gate_results': [gate]}}
    for name, value in files.items():
        Path(directory, name).write_text(json.dumps(value), encoding='utf-8')
    Path(directory, 'target-release-set-id.txt').write_text('immutable-release', encoding='utf-8')
    return True
bindings['download'] = blocked_observation_fixture
facts = bindings['collect_observation']()
assert json.loads((facts['directory'] / 'provider-observation.json').read_text())['provider_observation_input']['remote_migrations'] == ['current.sql']
try:
    bindings['fresh_observation']()
except bindings['TypedStop'] as stop:
    assert stop.kind == 'PREPARE_BLOCKED' and stop.owner_diagnostic == gate
else:
    raise AssertionError('blocked preparation acquired new transaction admission')
print('Actual post-state facts and blocked new-prepare separation PASS')
# Exercise the actual private typed authorization adapter. No public
# issue comment contains Cloudflare target IDs or a TransactionId.
from types import SimpleNamespace
apply_comment = {'id': 55, 'body': '/d1 apply', 'author_association': 'OWNER',
                 'user': {'login': 'owner'}, 'created_at': 1600, 'updated_at': 1600,
                 'issue_url': 'https://api.github.com/repos/owner/repository/issues/870',
                 'html_url': 'https://github.com/owner/repository/issues/870#issuecomment-55'}
refresh_comment = dict(apply_comment, id=56, body='/d1 refresh',
                       html_url='https://github.com/owner/repository/issues/870#issuecomment-56')
prepared = {'id': 101, 'status': 'completed', 'conclusion': 'success', 'updated_at': 1500}
operator_run = {'created_at': 1650}
transaction = {'transaction_id': 'b' * 64, 'transaction_plan': {
    'target': {'environment': 'staging', 'account_id': 'account',
               'database_id': 'database', 'database_name': 'catalog'},
    'phase': 'ORDINARY', 'allowed_provider_effects': ['D1_MIGRATIONS_APPLY_EXACT_PLAN'],
    'observed_at_unix_seconds': 1200}}
candidate = {'transaction': transaction, 'run_id': 101, 'fresh_until': 1900}
bindings['APPLY_COMMENT_ID'] = '55'
bindings['SHORT_REFRESH_COMMENT_ID'] = '56'
bindings['REPO'] = 'owner/repository'
bindings['AUTH_TOOL'] = 'typed-authorization'
bindings['GITHUB_RUN_ID'] = '202'
bindings['os'] = SimpleNamespace(environ={'GITHUB_RUN_ID': '202'})
bindings['epoch'] = int
bindings['compact'] = lambda value: json.dumps(value, sort_keys=True, separators=(',', ':'))
def apply_gh(endpoint):
    if endpoint.endswith('/comments?per_page=100&page=1'):
        return []
    if endpoint.endswith('/comments/55'):
        return apply_comment
    if endpoint.endswith('/comments/56'):
        return refresh_comment
    if endpoint.endswith('/actions/runs/101'):
        return prepared
    if endpoint.endswith('/actions/runs/202'):
        return operator_run
    raise AssertionError('unexpected GitHub authority read: ' + endpoint)
bindings['gh_json'] = apply_gh
def authorize_fixture(args, **kwargs):
    authorization = json.loads(Path(args[args.index('--authorization-json') + 1]).read_text())
    assert authorization['transaction_id'] == transaction['transaction_id']
    assert authorization['target'] == transaction['transaction_plan']['target']
    assert authorization['authorized_provider_effects'] == ['D1_MIGRATIONS_APPLY_EXACT_PLAN']
    assert authorization['authorization_reference'] == apply_comment['html_url']
    return SimpleNamespace(returncode=0, stdout=json.dumps({
        'status': 'AUTHORIZATION_VERIFIED', 'transaction_id': transaction['transaction_id'],
        'authorization_digest': 'c' * 64}))
bindings['shell'] = authorize_fixture
check_apply = bindings['valid_authorizations']
assert len(check_apply(candidate, 870)['valid']) == 1
for changed in ({'author_association': 'NONE'}, {'updated_at': 1601},
                {'created_at': 1499, 'updated_at': 1499},
                {'created_at': 1651, 'updated_at': 1651},
                {'body': '/d1 operator'}, {'issue_url': 'wrong-issue'}):
    original = dict(apply_comment)
    apply_comment.update(changed)
    outcome = check_apply(candidate, 870)
    assert not outcome['valid'] and len(outcome['rejected']) == 1
    apply_comment.clear()
    apply_comment.update(original)
check_refresh = bindings['valid_short_refresh_intent']
assert check_refresh({'run_id': 101}, 870) is True
for changed in ({'author_association': 'NONE'}, {'updated_at': 1601},
                {'created_at': 1499, 'updated_at': 1499},
                {'created_at': 1651, 'updated_at': 1651},
                {'body': '/d1 apply'}, {'issue_url': 'wrong-issue'}):
    original = dict(refresh_comment)
    refresh_comment.update(changed)
    must_stop(lambda: check_refresh({'run_id': 101}, 870), 'OWNER refresh intent is not bound')
    refresh_comment.clear()
    refresh_comment.update(original)
print('Exact OWNER apply authorization: bound, edited, foreign, early and late proof PASS')
