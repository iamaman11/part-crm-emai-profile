# D1 Standard Operator: extracted from the exact workflow run block.
import json
import os
import re
import subprocess
from datetime import datetime

repo = os.environ['GITHUB_REPOSITORY']
source = os.environ['SOURCE_SHA']
current_run_id = int(os.environ['CURRENT_OPERATOR_RUN_ID'])

def gh(endpoint):
    process = subprocess.run(['gh', 'api', endpoint], text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE, check=False)
    if process.returncode != 0:
        raise SystemExit(f'gh api failed for {endpoint}: {process.stderr.strip()}')
    return json.loads(process.stdout)

def epoch(value):
    return int(datetime.fromisoformat(value.replace('Z', '+00:00')).timestamp())

tracker = gh(f'repos/{repo}/issues/266')
body = tracker.get('body')
if not isinstance(body, str):
    raise SystemExit('live stage pointer #266 has no readable body')
matches = re.findall(r'^CURRENT_STAGE_ISSUE = #([1-9][0-9]*)$', body, re.MULTILINE)
if len(matches) != 1:
    raise SystemExit('live stage pointer #266 does not select exactly one CURRENT stage issue')
issue = int(matches[0])

# Refresh comments are one-shot intents for the accepted main that
# existed when the OWNER posted them. Older comments must not
# block a manual dispatch against a newer immutable main.
source_commit = gh(f'repos/{repo}/commits/{source}')
source_date = ((source_commit.get('commit') or {}).get('committer') or {}).get('date')
if not isinstance(source_date, str) or not source_date:
    raise SystemExit('exact accepted-main source commit has no committer timestamp')
source_epoch = epoch(source_date)

commands = []
page = 1
while True:
    comments = gh(f'repos/{repo}/issues/{issue}/comments?per_page=100&page={page}')
    if not isinstance(comments, list):
        raise SystemExit('CURRENT stage issue comments response is not a list')
    for comment in comments:
        if comment.get('author_association') != 'OWNER' or comment.get('created_at') != comment.get('updated_at'):
            continue
        created = epoch(comment['created_at'])
        if created < source_epoch:
            continue
        text = comment.get('body')
        if text == '/d1 operator':
            commands.append((created, int(comment['id']), 'operator', ''))
            continue
        if text == '/d1 apply':
            commands.append((created, int(comment['id']), 'operator_apply', ''))
            continue
        if text == '/d1 refresh':
            commands.append((created, int(comment['id']), 'operator_refresh_current', ''))
            continue
        match = re.fullmatch(r'/d1 operator-refresh ([0-9a-f]{64})', text or '')
        if match is not None:
            commands.append((created, int(comment['id']), 'operator_refresh', match.group(1)))
    if len(comments) < 100:
        break
    page += 1

requested = ''
apply_comment_id = ''
short_refresh_comment_id = ''
if commands:
    commands.sort(reverse=True)
    created, comment_id, kind, transaction_id = commands[0]
    if kind in ('operator_refresh', 'operator_apply', 'operator_refresh_current'):
        expected_title = f'D1 operator comment transport / issue_comment / {comment_id} / {source}'
        routes_doc = gh(f'repos/{repo}/actions/workflows/d1-operator-comment-router.yml/runs?event=issue_comment&branch=main&per_page=100')
        routes = [run for run in (routes_doc.get('workflow_runs') or [])
                  if run.get('display_title') == expected_title
                  and run.get('head_sha') == source]
        if len(routes) != 1:
            raise SystemExit('exact OWNER refresh comment has missing or ambiguous router run')
        route = routes[0]
        if int(route.get('run_attempt') or 0) != 1 or epoch(route['created_at']) < created:
            raise SystemExit('exact OWNER refresh router provenance is invalid')
        operator_doc = gh(f'repos/{repo}/actions/workflows/d1-operator.yml/runs?event=workflow_dispatch&branch=main&per_page=100')
        earliest = [run for run in (operator_doc.get('workflow_runs') or [])
                    if run.get('head_sha') == source
                    and run.get('path') == '.github/workflows/d1-operator.yml'
                    and int(run.get('run_attempt') or 0) == 1
                    and epoch(run['created_at']) >= epoch(route['created_at']) - 5]
        earliest.sort(key=lambda run: (epoch(run['created_at']), int(run.get('run_number') or 0), int(run['id'])))
        if earliest and int(earliest[0]['id']) == current_run_id:
            if kind == 'operator_refresh':
                requested = transaction_id
            elif kind == 'operator_apply':
                apply_comment_id = str(comment_id)
            else:
                short_refresh_comment_id = str(comment_id)

with open(os.environ['GITHUB_ENV'], 'a', encoding='utf-8') as handle:
    handle.write(f'REFRESH_STALE_TRANSACTION_ID={requested}\n')
    handle.write(f'D1_APPLY_COMMENT_ID={apply_comment_id}\n')
    handle.write(f'D1_SHORT_REFRESH_COMMENT_ID={short_refresh_comment_id}\n')
print(f'D1_REFRESH_INTENT={requested or "NONE"}')
print(f'D1_APPLY_INTENT={"PRESENT" if apply_comment_id else "NONE"}')
print(f'D1_SHORT_REFRESH_INTENT={"PRESENT" if short_refresh_comment_id else "NONE"}')
