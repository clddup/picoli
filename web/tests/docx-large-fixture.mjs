// A real, sparse 1.25 GiB classic ZIP/DOCX. Only small headers and CRC chunks
// are allocated; its opaque padding part is never expanded by the compressor.
import { openAsBlob } from 'node:fs';
import { open, mkdtemp, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { crc32 } from 'node:zlib';
import { wordParts, zipParts } from './docx-fixtures.mjs';

export async function largeWordFixture({ directory } = {}) {
  const ownDirectory = !directory;
  const dir = directory ?? await mkdtemp(join(tmpdir(),'picoli-large-docx-'));
  const path = join(dir,'large-1.25GiB.docx');
  const paddingBytes = 1280 * 1024 * 1024;
  const parts=wordParts({store:true,broken:false});
  parts[0]={...parts[0],data:parts[0].data.replace('</Types>','<Default Extension="bin" ContentType="application/octet-stream"/></Types>')};
  const small=zipParts(parts,{store:true,comment:''});
  const oldEnd=small.length-22,oldDirectory=small.readUInt32LE(oldEnd+16),count=small.readUInt16LE(oldEnd+10);
  const name=Buffer.from('word/embeddings/opaque-padding.bin');
  const block=Buffer.alloc(1024*1024);let crc=0;
  for(let i=0;i<1280;i++)crc=crc32(block,crc);
  const local=Buffer.alloc(30+name.length);local.writeUInt32LE(0x04034b50);local.writeUInt16LE(20,4);local.writeUInt16LE(0x800,6);local.writeUInt32LE(crc,14);local.writeUInt32LE(paddingBytes,18);local.writeUInt32LE(paddingBytes,22);local.writeUInt16LE(name.length,26);name.copy(local,30);
  const central=Buffer.alloc(46+name.length);central.writeUInt32LE(0x02014b50);central.writeUInt16LE(20,4);central.writeUInt16LE(20,6);central.writeUInt16LE(0x800,8);central.writeUInt32LE(crc,16);central.writeUInt32LE(paddingBytes,20);central.writeUInt32LE(paddingBytes,24);central.writeUInt16LE(name.length,28);central.writeUInt32LE(oldDirectory,42);name.copy(central,46);
  const nextDirectory=oldDirectory+local.length+paddingBytes;
  const directoryBytes=Buffer.concat([small.subarray(oldDirectory,oldEnd),central]);
  const end=Buffer.alloc(22);end.writeUInt32LE(0x06054b50);end.writeUInt16LE(count+1,8);end.writeUInt16LE(count+1,10);end.writeUInt32LE(directoryBytes.length,12);end.writeUInt32LE(nextDirectory,16);
  const handle=await open(path,'wx');
  try{
    await handle.write(small.subarray(0,oldDirectory),0,oldDirectory,0);
    await handle.write(local,0,local.length,oldDirectory);
    await handle.write(directoryBytes,0,directoryBytes.length,nextDirectory);
    await handle.write(end,0,end.length,nextDirectory+directoryBytes.length);
  }finally{await handle.close();}
  const blob=await openAsBlob(path);
  const file=new File([blob],'large-1.25GiB.docx');
  return{file,path,paddingBytes,async cleanup(){if(ownDirectory)await rm(dir,{recursive:true,force:true});else await rm(path);}};
}
