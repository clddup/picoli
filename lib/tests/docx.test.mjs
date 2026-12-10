import test from 'node:test';
import assert from 'node:assert/strict';
import { inspectDocx, compressDocx } from '../docx.js';
import { compressBatch } from '../engine-client.js';
import { wordFixture, wordParts, zipParts, unzipParts } from './docx-fixtures.mjs';

function header() {
  const b=new Uint8Array(80),v=new DataView(b.buffer);b.set([137,80,78,71,13,10,26,10]);v.setUint32(8,13);v.setUint32(12,0x49484452);v.setUint32(16,20);v.setUint32(20,10);return b;
}
function harness(count=3,{sizes=[],replaced=true,readFailure=false}={}) {
  const media=Array.from({length:count},(_,i)=>({name:`word/media/${i}.png`,size:sizes[i]??80}));
  const reads=[],batches=[],strengths=[],progress=[];let packed=false;
  const file=new File([new Uint8Array(10000)],'test.docx');
  const archive={media,async read(entry){reads.push(entry);if(readFailure)throw Error('CRC 校验失败');return header();},async replace(map){packed=true;return{blob:replaced&&map.size?new Blob(['smaller docx']):file,replacedNames:replaced?[...map.keys()].map(e=>e.name):[]};}};
  const imageBatch=async(items,strength,options)=>{batches.push(items);strengths.push(strength);for(const item of items){options.signal?.throwIfAborted();options.onStart(item);options.onResult(item,{buffer:header().slice(0,24).buffer});}};
  return{file,archive,reads,batches,strengths,progress,imageBatch,options:{archive,imageBatch,onProgress:p=>progress.push(p)},get packed(){return packed;}};
}

test('inspects only direct JPG/PNG media and reports other media separately',async()=>{
  const info=await inspectDocx(wordFixture());assert.equal(info.imageCount,5);assert.equal(info.otherMediaCount,1);
  const textOnly=await inspectDocx(wordFixture({textOnly:true}));assert.equal(textOnly.imageCount,0);
});

test('zero strength dispatches image work and reports progress through packing',async()=>{
  const h=harness(),result=await compressDocx(h.file,0,h.options);
  assert.equal(h.reads.length,3);assert.deepEqual(h.strengths,[0,0,0]);assert.equal(h.packed,true);assert.notEqual(result.blob,h.file);
  assert.deepEqual(result.stats,{total:3,processed:3,compressed:3,converted:0,skipped:0,unchanged:0});
  assert.equal(h.progress[0].phase,'reading');assert.ok(h.progress.some(p=>p.phase==='compressing'));assert.equal(h.progress.at(-2).phase,'packing');assert.equal(h.progress.at(-1).phase,'done');assert.equal(h.progress.at(-1).processed,3);
});

test('image-free documents return original bytes without image work at any strength',async()=>{
  for(const strength of[0,50]){const h=harness(0);const result=await compressDocx(h.file,strength,h.options);assert.equal(result.blob,h.file);assert.equal(h.reads.length,0);assert.equal(h.batches.length,0);assert.equal(h.packed,false);assert.deepEqual(result.stats,{total:0,processed:0,compressed:0,converted:0,skipped:0,unchanged:0});assert.equal(h.progress.at(-1).phase,'done');}
});

test('zero strength retains original document when image results cannot save bytes',async()=>{
  const h=harness();let calls=0;
  h.options.imageBatch=async(items,strength,o)=>{calls++;assert.equal(strength,0);for(const item of items)o.onResult(item,{buffer:new Uint8Array(item.file.size).buffer});};
  h.archive.replace=async map=>{assert.equal(map.size,0);return{blob:h.file,replacedNames:[]};};
  const result=await compressDocx(h.file,0,h.options);assert.equal(calls,3);assert.equal(h.reads.length,3);assert.equal(result.blob,h.file);assert.deepEqual(result.stats,{total:3,processed:3,compressed:0,converted:0,skipped:0,unchanged:3});assert.equal(h.progress.at(-1).phase,'done');
});

test('validates strength and cancellation before opening or reading anything',async()=>{
  const h=harness();for(const strength of[-1,101,1.5,undefined])await assert.rejects(compressDocx(h.file,strength,h.options),/0–100/);
  const controller=new AbortController();controller.abort();await assert.rejects(compressDocx(h.file,50,{...h.options,signal:controller.signal}),{name:'AbortError'});assert.equal(h.reads.length,0);
});

test('rolling source window refills without waiting for its oldest image',async()=>{
  const h=harness(18), pending=[];
  h.options.imageBatch=(items,strength,o)=>new Promise(resolve=>{
    pending.push(()=>{for(const item of items)o.onResult(item,{buffer:header().slice(0,24).buffer});resolve();});
  });
  const work=compressDocx(h.file,50,h.options);
  const flush=()=>new Promise(resolve=>setImmediate(resolve));
  await flush();assert.equal(h.reads.length,8);assert.equal(pending.length,8);
  pending[1]();await flush();
  assert.equal(h.reads.length,9,'one completion admits the ninth source while the first is still busy');
  assert.equal(pending.length,9);
  for(let i=0;i<18;i++){if(i!==1)pending[i]();await flush();}
  const result=await work;
  assert.equal(result.stats.processed,18);assert.equal(result.stats.compressed,18);
  assert.equal(h.progress.at(-1).phase,'done');
});

test('rolling source byte budget still serializes images that cannot coexist',async()=>{
  const h=harness(3,{sizes:[20*1024*1024,20*1024*1024,20*1024*1024]}),pending=[];
  h.options.imageBatch=(items,strength,o)=>new Promise(resolve=>{
    pending.push(()=>{for(const item of items)o.onResult(item,{buffer:header().slice(0,24).buffer});resolve();});
  });
  const work=compressDocx(h.file,50,h.options),flush=()=>new Promise(resolve=>setImmediate(resolve));
  for(let i=0;i<3;i++){await flush();assert.equal(h.reads.length,i+1);pending[i]();}
  const result=await work;assert.equal(result.stats.processed,3);
});

test('oversized individual media stays raw without rejecting the whole Word file',async()=>{
  for(const strength of[0,50]){
    const h=harness(3,{sizes:[256*1024*1024+1,80,80]});const result=await compressDocx(h.file,strength,h.options);
    assert.equal(h.reads.length,2);assert.equal(result.stats.skipped,1);assert.equal(result.stats.compressed,2);assert.equal(result.stats.processed,3);assert.deepEqual(h.strengths,[strength,strength]);
  }
});

test('retains prior image results as Blobs rather than document-wide ArrayBuffers',async()=>{
  const h=harness(9);h.archive.replace=async map=>{assert.equal(map.size,9);assert.ok([...map.values()].every(value=>value instanceof Blob));return{blob:h.file,replacedNames:[]};};await compressDocx(h.file,50,h.options);
});

test('counts only replacements actually used by archive writer',async()=>{
  for(const strength of[0,50]){const h=harness(3,{replaced:false});const result=await compressDocx(h.file,strength,h.options);assert.equal(h.reads.length,3);assert.deepEqual(h.strengths,[strength,strength,strength]);assert.equal(h.packed,true);assert.equal(result.blob,h.file);assert.equal(result.stats.processed,3);assert.equal(result.stats.compressed,0);assert.equal(result.stats.unchanged,3);assert.equal(h.progress.at(-1).phase,'done');}
});

test('unsupported and failed individual images remain present, with bounded warnings',async()=>{
  const h=harness(9);h.options.imageBatch=async(items,s,o)=>{for(const item of items)o.onError(item,Error('不支持的色彩配置'));};const result=await compressDocx(h.file,50,h.options);assert.equal(result.stats.skipped,9);assert.equal(result.stats.processed,9);assert.equal(result.stats.compressed,0);assert.equal(result.warnings.length,5);
});

test('archive CRC/inflation failures reject the whole document without packing',async()=>{
  const h=harness(2,{readFailure:true});await assert.rejects(compressDocx(h.file,50,h.options),/CRC/);assert.equal(h.packed,false);
});

test('archive read failure stops workers already compressing and never packs a partial Word', {timeout:2000}, async()=>{
  const h=harness(2),workers=[];let started,reads=0;
  const firstStarted=new Promise(resolve=>{started=resolve;});
  h.archive.read=async()=>{if(reads++===0)return header();await firstStarted;throw Error('archive CRC');};
  h.options.imageBatch=(items,strength,options)=>compressBatch(items,strength,{...options,workerFactory:()=>{
    const worker={stopped:false,postMessage(){started();},terminate(){this.stopped=true;}};workers.push(worker);return worker;
  }});
  await assert.rejects(compressDocx(h.file,50,h.options),/archive CRC/);
  assert.equal(workers.length,1);assert.ok(workers.every(w=>w.stopped));assert.equal(h.packed,false);
});

test('abort between phases or during image dispatch never returns a partial document',async()=>{
  for(const stage of['reading','compressing','packing']){
    const h=harness(),controller=new AbortController();await assert.rejects(compressDocx(h.file,50,{...h.options,signal:controller.signal,onProgress:p=>{if(p.phase===stage)controller.abort();}}),{name:'AbortError'});
  }
});

test('fatal image-pool failures propagate and final output cannot exceed source',async()=>{
  const h=harness();await assert.rejects(compressDocx(h.file,50,{...h.options,imageBatch:async()=>{throw Error('pool failure');}}),/pool failure/);assert.equal(h.packed,false);
  h.archive.replace=async()=>({blob:new Blob([new Uint8Array(10001)]),replacedNames:[]});await assert.rejects(compressDocx(h.file,50,h.options),/大于原文件/);
});

test('actual ZIP orchestration preserves non-media records and no-op packages byte-exact',async()=>{
  const input=wordFixture({store:true,broken:false}),before=unzipParts(await input.arrayBuffer());
  const result=await compressDocx(input,50,{imageBatch:async(items,s,o)=>{for(const item of items)o.onResult(item,{buffer:header().slice(0,24).buffer});}});
  const after=unzipParts(await result.blob.arrayBuffer());assert.deepEqual([...after.keys()],[...before.keys()]);
  for(const [name,part]of before)if(!/word\/media\/.*\.png$/.test(name))assert.deepEqual(after.get(name).local,part.local,name);
  let processed=0;
  const zero=await compressDocx(input,0,{imageBatch:async(items,strength,o)=>{assert.equal(strength,0);for(const item of items){processed++;o.onResult(item,{buffer:await item.file.arrayBuffer()});}}});assert.equal(processed,4);assert.equal(zero.stats.processed,4);assert.equal(zero.stats.unchanged,4);assert.equal(zero.blob,input);
});

test('safety declarations reject custom signature origins and hidden macro content types',async()=>{
  for(const value of['application/vnd.openxmlformats-package.digital-signature-xmlsignature+xml','application/vnd.openxmlformats-package.digital-sig&#110;ature-origin','application/vnd.ms-word.document.macroEnabled.main+xml']){
    const parts=wordParts();parts[0]={...parts[0],data:`<Types><Override ContentType="${value}" PartName="/custom/data.xml"/></Types>`};await assert.rejects(inspectDocx(new File([zipParts(parts)],'custom.docx')),/签名|包含宏/);
  }
  const parts=wordParts();parts[1]={...parts[1],data:'<Relationships><Relationship Type="http://schemas.openxmlformats.org/package/2006/relationships/digital-signature/origin" Target="custom/origin.xml"/></Relationships>'};await assert.rejects(inspectDocx(new File([zipParts(parts)],'custom.docx')),/签名/);
});

test('metadata safety scan supports UTF-16 and rejects entities or excessive metadata',async()=>{
  for(const data of[Buffer.from('﻿<Types>digital-signature</Types>','utf16le'),Buffer.from('<!DOCTYPE x [<!ENTITY s "digital-signature">]><Types>&s;</Types>')]){const parts=wordParts();parts[0]={...parts[0],data};await assert.rejects(inspectDocx(new File([zipParts(parts)],'custom.docx')),/签名|实体/);}
  const parts=wordParts();parts[0]={...parts[0],data:'x'.repeat(1024*1024+1)};await assert.rejects(inspectDocx(new File([zipParts(parts)],'large-metadata.docx')),/限制/);
});
