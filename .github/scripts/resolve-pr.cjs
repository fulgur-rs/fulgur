// Fork runs can have an empty pull_requests array. Never trust a PR number
// from a run title without binding it to GitHub's run and current PR data.
module.exports = async ({github, context, core}) => {
  const run = context.payload.workflow_run;
  const match = /^PR ([1-9]\d*) (opened|synchronize|reopened|closed|edited|submitted|dismissed)$/.exec(run.display_title);
  if (!match) throw new Error('Unexpected PR event title');
  const [, number, action] = match;
  const review = ['submitted', 'dismissed'].includes(action);
  if (run.event !== (review ? 'pull_request_review' : 'pull_request')) {
    throw new Error('Inconsistent PR event');
  }
  const {data: pr} = await github.rest.pulls.get({...context.repo, pull_number: Number(number)});
  if (!run.head_repository || pr.head.repo?.id !== run.head_repository.id ||
      pr.head.ref !== run.head_branch ||
      pr.base.repo.id !== context.payload.repository.id ||
      pr.state !== (action === 'closed' ? 'closed' : 'open')) {
    core.info('Ignoring stale or unrelated PR event');
    return;
  }
  // Labels follow the live title even when a push overtakes the open/edit
  // notification. A push alone must never undo a manual label override.
  if (action === 'opened' || action === 'edited') {
    core.setOutput('label', String(pr.number));
  }
  if (pr.head.sha !== run.head_sha) return;
  core.setOutput('number', String(pr.number));
  core.setOutput('sha', pr.head.sha);
  core.setOutput('action', action);
};
