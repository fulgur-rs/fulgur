const assert = require('node:assert/strict');
const test = require('node:test');
const resolve = require('./resolve-pr.cjs');

async function simulate(run = {}, pr = {}) {
  const outputs = {};
  const context = {
    repo: {owner: 'example', repo: 'base'},
    payload: {
      repository: {id: 1},
      workflow_run: {
        event: 'pull_request', display_title: 'PR 17 opened', pull_requests: [],
        head_branch: 'topic', head_repository: {id: 2}, head_sha: 'abc', ...run,
      },
    },
  };
  async function get(args) {
    assert.deepEqual(args, {...context.repo, pull_number: 17});
    return {data: {
      number: 17, state: 'open', base: {repo: {id: 1}},
      head: {repo: {id: 2}, ref: 'topic', sha: 'abc'}, ...pr,
    }};
  }
  const core = {info() {}, setOutput(key, value) { outputs[key] = value; }};
  await resolve({context, github: {rest: {pulls: {get}}}, core});
  return outputs;
}

test('fork runs need no associated PR list or artifact', async () => {
  assert.deepEqual(await simulate(), {label: '17', number: '17', action: 'opened', sha: 'abc'});
  const review = await simulate({event: 'pull_request_review', display_title: 'PR 17 dismissed'});
  assert.equal(review.action, 'dismissed');
  assert.equal((await simulate({display_title: 'PR 17 closed'}, {state: 'closed'})).action, 'closed');
});

test('ignore stale branches, mismatched repositories and closed PRs', async () => {
  for (const run of [
    {head_repository: null}, {head_repository: {id: 3}}, {head_branch: 'other'},
    {display_title: 'PR 17 closed'},
  ]) assert.deepEqual(await simulate(run), {});
  assert.deepEqual(await simulate({}, {state: 'closed'}), {});
  assert.deepEqual(await simulate({}, {base: {repo: {id: 3}}}), {});
});

test('reject malformed or inconsistent routing hints', async () => {
  await assert.rejects(simulate({display_title: 'PR 17; echo opened'}), /Unexpected/);
  await assert.rejects(simulate({display_title: 'PR 17 submitted'}), /Inconsistent/);
  await assert.rejects(simulate({event: 'push'}), /Inconsistent/);
});

test('a concurrent push only preserves title-based work', async () => {
  for (const action of ['opened', 'edited']) {
    assert.deepEqual(await simulate({display_title: 'PR 17 ' + action, head_sha: 'old'}), {label: '17'});
  }
  assert.deepEqual(await simulate({display_title: 'PR 17 synchronize', head_sha: 'old'}), {});
  assert.equal((await simulate({display_title: 'PR 17 synchronize'})).label, undefined);
});
