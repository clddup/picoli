// Real WASM + real compression-worker protocol inside synthetic DOCX packages.
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { Worker } from 'node:worker_threads';
import { inspectDocx, compressDocx } from '../docx.js';
import { compressBatch } from '../engine-client.js';
import { initSync, baseline_encode } from '../pkg/picoli_wasm.js';
import { decodeLosslessPng } from '../../scripts/wasm-bench-fixtures.mjs';
import { wordFixture, unzipParts } from './docx-fixtures.mjs';

const compiled=await WebAssembly.compile(await readFile(new URL('../pkg/picoli_wasm_bg.wasm',import.meta.url)));
initSync({module:compiled});
const jpeg=await readFile(new URL('../../scripts/fixtures/photo-noise.jpg',import.meta.url));
let created=0,terminated=0,moduleRequests=0;
function workerFactory(){
  const worker=new Worker(new URL('./worker-smoke-adapter.mjs',import.meta.url));created++;
  const adapter={onmessage:null,onerror:null,onmessageerror:null,postMessage:(...args)=>worker.postMessage(...args),terminate(){terminated++;void worker.terminate();}};
  worker.on('message',data=>{if(data.type==='wasm-module-request')moduleRequests++;adapter.onmessage?.({data});});
  worker.on('error',error=>adapter.onerror?.({message:error.message,preventDefault(){}}));
  worker.on('messageerror',error=>adapter.onmessageerror?.(error));
  return adapter;
}
const imageBatch=(entries,strength,options)=>compressBatch(entries,strength,{...options,workerFactory,moduleLoader:()=>compiled,concurrency:2});
const records=[];
for(const configuration of[{store:true},{store:false},{store:false,largeXml:true}]){
  const input=wordFixture({...configuration,jpeg});const source=unzipParts(await input.arrayBuffer());
  const info=await inspectDocx(input);assert.equal(info.imageCount,6);assert.equal(info.otherMediaCount,1);
  for(const strength of[0,50,95]){
    const beforeWorkers=created;
    const progress=[];
    const result=await compressDocx(input,strength,{archive:info.archive,imageBatch,onProgress:p=>progress.push(p)});
    const actual=unzipParts(await result.blob.arrayBuffer());
    assert.ok(result.blob.size<=input.size);assert.deepEqual([...actual.keys()],[...source.keys()]);
    assert.ok(created>beforeWorkers,'every strength dispatches image workers');
    assert.ok(result.stats.compressed>0);assert.equal(result.stats.skipped,1);assert.equal(result.stats.processed,6);
    assert.ok(progress.some(p=>p.phase==='compressing'));assert.ok(progress.some(p=>p.phase==='packing'));assert.equal(progress.at(-1).phase,'done');assert.equal(progress.at(-1).processed,6);
    for(const[name,part]of source){
      const output=actual.get(name);
      if(!/^word\/media\/.*\.(png|jpg)$/i.test(name)||name.endsWith('broken.png')){assert.deepEqual(output.local,part.local,name);continue;}
      assert.ok(output.data.length<=part.data.length,name);
      const decoded=decodeLosslessPng(Buffer.from(baseline_encode(output.data,'png',0)));
      const reference=decodeLosslessPng(Buffer.from(baseline_encode(part.data,'png',0)));
      assert.equal(decoded.width,reference.width);assert.equal(decoded.height,reference.height);
      for(let i=0;i<reference.pixels.length;i+=4){assert.equal(decoded.pixels[i+3],reference.pixels[i+3]);if(!reference.pixels[i+3])assert.deepEqual(decoded.pixels.subarray(i,i+3),reference.pixels.subarray(i,i+3));}
    }
    assert.equal(created,terminated,'all image workers are recycled after a batch');
    records.push({zip:configuration.store?'store':configuration.largeXml?'deflate-large-xml':'deflate',strength,input_bytes:input.size,output_bytes:result.blob.size,compressed:result.stats.compressed,skipped:result.stats.skipped});
  }
}
const text=wordFixture({textOnly:true});assert.equal((await compressDocx(text,50,{imageBatch})).blob,text);
console.log(JSON.stringify({docx_wasm_cases:records.length,all_checks_passed:true,created,terminated,moduleRequests,records},null,2));
