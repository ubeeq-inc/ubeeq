import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';

const workflow = name => readFileSync(new URL(`../../.github/workflows/${name}.yml`, import.meta.url), 'utf8');
const guarded = text => {
  assert.match(text, /if:.*github\.ref == 'refs\/heads\/main'.*vars\.DEV_DEPLOYMENTS_ENABLED == 'true'/);
};
test('both profile entry points invoke the current guarded Rust workflows', () => {
  const wrapper = workflow('aws-dev-deploy');
  for (const profile of ['single-cell', 'regional-multi-cell']) {
    const job = wrapper.split(`  ${profile}:`)[1].split(/\n  [a-z]/)[0];
    guarded(job);
    assert.match(job, new RegExp(`inputs.profile == '${profile}'`));
  }
  assert.match(wrapper, /uses: \.\/\.github\/workflows\/aws-dev-single-cell-rust.yml/);
  assert.match(wrapper, /uses: \.\/\.github\/workflows\/aws-dev-multi-cell-live.yml/);
});
test('direct entry points cannot bypass the deployment hold', () => {
  for (const [file] of [
    ['aws-dev-single-cell-rust', ['qualify']],
    ['aws-dev-multi-cell-live', ['live-validation']],
    ['aws-live-conformance', ['conformance']],
  ]) {
    const text = workflow(file);
    // Every credential-bearing job must carry the hold guard, including direct dispatch.
    const sections = text.split('jobs:')[1].split(/(?=^  [a-z][a-z0-9-]*:\s*$)/m);
    const privileged = sections.filter(section => /id-token: write|configure-aws-credentials/.test(section));
    assert.ok(privileged.length > 0, file);
    for (const section of privileged) guarded(section);
  }
});
