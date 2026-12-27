import test from 'node:test';
import assert from 'node:assert/strict';
import {artifactPath} from '../src/artifact-path.mjs';
test('node-local file and sandbox links normalize before preview and cache lookup',()=>{
 assert.equal(artifactPath('file:///workspace/space%20name.txt'),'/workspace/space name.txt');
 assert.equal(artifactPath('sandbox:/home/ubuntu/Bob_Studio/projects/longhua_3d_models/04_renders/roof_air/L7_L8_screen_review.pdf'),'/home/ubuntu/Bob_Studio/projects/longhua_3d_models/04_renders/roof_air/L7_L8_screen_review.pdf');
 assert.equal(artifactPath('sandbox:///workspace/space%20name.csv'),'/workspace/space name.csv');
 assert.equal(artifactPath('sandbox:/C:/work/report.pdf'),'C:/work/report.pdf');
 assert.equal(artifactPath('sandbox:docs/report.pdf'),'docs/report.pdf');
 assert.equal(artifactPath('docs/test.md:12:4'),'docs/test.md');
 for(const value of [
  'file://host/workspace/a.txt',
  'file:///workspace/a.txt?token=x',
  'file:///workspace/a.txt#x',
  'file:///workspace/%00.txt',
  'file:///workspace/%XX.txt',
  'sandbox://host/workspace/a.pdf',
  'sandbox:/workspace/a.pdf?token=x',
  'sandbox:/workspace/a.pdf#page=2',
  'sandbox:/workspace/%00.pdf',
  'sandbox:/workspace/%XX.pdf',
 ])assert.equal(artifactPath(value),value);
});
