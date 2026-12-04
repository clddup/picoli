import test from 'node:test';
import assert from 'node:assert/strict';
import { openDocx } from '../docx-archive.js';
import { largeWordFixture } from './docx-large-fixture.mjs';

test('admits and raw-copies a real 1.25 GiB package without whole-file ArrayBuffers',async()=>{
  const fixture=await largeWordFixture();
  try{
    const reads=[];
    const source={name:fixture.file.name,size:fixture.file.size,arrayBuffer(){assert.fail('must never materialize the document');},slice(start,end){
      const part=fixture.file.slice(start,end),read=part.arrayBuffer.bind(part);
      part.arrayBuffer=()=>{reads.push(end-start);assert.ok(end-start<=65557,'only bounded headers/images are read');return read();};return part;
    }};
    assert.ok(source.size>1024**3);
    const archive=await openDocx(source);
    assert.equal(archive.media.length,4);
    assert.equal(archive.entries.find(e=>e.name.endsWith('opaque-padding.bin')).size,fixture.paddingBytes);
    const image=archive.media[0];
    const result=await archive.replace(new Map([[image,new Blob([new Uint8Array([1,2,3])])]]));
    assert.ok(result.blob.size<source.size);assert.ok(result.blob.size>1024**3);
    assert.deepEqual(result.replacedNames,[image.name]);
    const reopened=await openDocx(new File([result.blob],'output.docx'));
    assert.equal(reopened.entries.find(e=>e.name.endsWith('opaque-padding.bin')).size,fixture.paddingBytes);
    assert.deepEqual(await reopened.read(reopened.media[0]),new Uint8Array([1,2,3]));
    assert.ok(reads.reduce((a,b)=>a+b,0)<256*1024);
  }finally{await fixture.cleanup();}
});
