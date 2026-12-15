import test from 'node:test';
import assert from 'node:assert/strict';
import { parseMessageMarkdown as parse, inlineMarkdown, safeMessageUrl } from '../src/message-markdown.mjs';
test('headings, emphasis, quote and fenced code are structural nodes',()=>{
  const a=parse('# Title\n\n**bold** and `code`\n\n> quote\n\n```js\n<script>literal</script>\n```');
  assert.deepEqual(a.map(x=>x.tag),['h1','p','blockquote','pre']);
  assert.equal(a[1].children[0].tag,'strong');
  assert.equal(a[3].children[0].children[0],'<script>literal</script>');
});
test('table and nested numbered lists retain content',()=>{
  assert.equal(parse('| Name | Result |\n| --- | --- |\n| A | **OK** |')[0].tag,'table-wrap');
  const a=parse('3. three\n   - nested\n4. four')[0];
  assert.equal(a.start,3); assert.equal(a.children.length,2);
  assert.equal(a.children[0].children[1].tag,'ul');
});
test('unsafe URLs and credentials cannot become active links',()=>{
  for(const url of ['javascript:alert(1)','data:text/html,x','file:///a','//evil.test','https://u:p@example.test','https://example.test/\nfoo']) assert.equal(safeMessageUrl(url),null);
  assert.equal(safeMessageUrl('https://example.test/docs'),'https://example.test/docs');
});
test('raw HTML stays literal text, relative image is a reference',()=>{
  assert.equal(parse('<img src=x onerror=alert(1)>')[0].children[0],'<img src=x onerror=alert(1)>');
  const a=inlineMarkdown('![preview](snapshots/scene.png)')[0];
  assert.equal(a.tag,'image-reference'); assert.equal(a.href,null);
});
test('streaming unfinished fence retains all text',()=>{
  assert.equal(parse('```js\nconst x = 1;')[0].children[0].children[0],'const x = 1;');
});
test('long messages retain the final block without truncation',()=>{
  const a=parse(Array.from({length:300},(_,i)=>'## Section '+i+'\n\nBody '+i).join('\n\n')+'\n\nEND-OF-MESSAGE');
  assert.equal(a.at(-1).children[0],'END-OF-MESSAGE'); assert.equal(a.length,601);
});
test('angle-bracketed links and titles strip brackets and preserve spaces',()=>{
  const img=inlineMarkdown('[正视与斜视对比拼图](</home/ubuntu/Bob_Studio/projects/longhua_3d_models/04_renders/20261215_overview_v02_vps3.png>)')[0];
  assert.equal(img.tag,'reference');
  assert.equal(img.url,'/home/ubuntu/Bob_Studio/projects/longhua_3d_models/04_renders/20261215_overview_v02_vps3.png');
  assert.equal(img.href,null);

  const spaced=inlineMarkdown('[图](</home/ubuntu/My Folder/preview 01.png>)')[0];
  assert.equal(spaced.tag,'reference');
  assert.equal(spaced.url,'/home/ubuntu/My Folder/preview 01.png');
  assert.equal(spaced.href,null);

  const ext=inlineMarkdown('[地图](<https://map.bobbik.org/3d/>)')[0];
  assert.equal(ext.tag,'reference');
  assert.equal(ext.href,'https://map.bobbik.org/3d/');

  const unsafe=inlineMarkdown('[x](<javascript:alert(1)>)')[0];
  assert.equal(unsafe.href,null);

  const titled=inlineMarkdown('[a](notes.md "doc")')[0];
  assert.equal(titled.url,'notes.md');

  const styled=inlineMarkdown('**bold** __alt__ *em* ~~del~~');
  assert.deepEqual(styled.filter(n=>typeof n==='object').map(n=>[n.tag,n.children[0]]),[
    ['strong','bold'],['strong','alt'],['em','em'],['s','del']
  ]);
});
