// Public synthetic documents only. No installed Office app or private files needed.
import { deflateRawSync, inflateRawSync } from 'node:zlib';
import assert from 'node:assert/strict';
import { crc32 } from '../download.js';
import { syntheticPngs } from '../../scripts/wasm-bench-fixtures.mjs';

export function zipParts(parts, { store = false, comment = 'Picoli synthetic DOCX' } = {}) {
  const locals=[],centrals=[];let offset=0;
  for(const {name,data,method=store?0:8} of parts){
    const raw=Buffer.from(data),filename=Buffer.from(name),payload=method===8?deflateRawSync(raw):raw,crc=crc32(raw);
    const local=Buffer.alloc(30);local.writeUInt32LE(0x04034b50);local.writeUInt16LE(20,4);local.writeUInt16LE(0x800,6);local.writeUInt16LE(method,8);local.writeUInt32LE(crc,14);local.writeUInt32LE(payload.length,18);local.writeUInt32LE(raw.length,22);local.writeUInt16LE(filename.length,26);
    locals.push(local,filename,payload);
    const central=Buffer.alloc(46);central.writeUInt32LE(0x02014b50);central.writeUInt16LE(20,4);central.writeUInt16LE(20,6);central.writeUInt16LE(0x800,8);central.writeUInt16LE(method,10);central.writeUInt32LE(crc,16);central.writeUInt32LE(payload.length,20);central.writeUInt32LE(raw.length,24);central.writeUInt16LE(filename.length,28);central.writeUInt32LE(offset,42);centrals.push(central,filename);offset+=local.length+filename.length+payload.length;
  }
  const directory=Buffer.concat(centrals),tail=Buffer.alloc(22),note=Buffer.from(comment);tail.writeUInt32LE(0x06054b50);tail.writeUInt16LE(parts.length,8);tail.writeUInt16LE(parts.length,10);tail.writeUInt32LE(directory.length,12);tail.writeUInt32LE(offset,16);tail.writeUInt16LE(note.length,20);
  return Buffer.concat([...locals,directory,tail,note]);
}

// Independent ZIP reader/oracle for fixtures/output; not the production archive API.
export function unzipParts(input) {
  const b=Buffer.from(input);let end=b.length-22;
  while(end>=0 && (b.readUInt32LE(end)!==0x06054b50 || end+22+b.readUInt16LE(end+20)!==b.length))end--;
  assert.ok(end>=0);let p=b.readUInt32LE(end+16);const out=new Map();
  for(let i=0;i<b.readUInt16LE(end+10);i++){
    assert.equal(b.readUInt32LE(p),0x02014b50);const n=b.readUInt16LE(p+28),extra=b.readUInt16LE(p+30),comment=b.readUInt16LE(p+32),local=b.readUInt32LE(p+42),method=b.readUInt16LE(p+10),size=b.readUInt32LE(p+24),compressedSize=b.readUInt32LE(p+20),name=b.toString('utf8',p+46,p+46+n),start=local+30+b.readUInt16LE(local+26)+b.readUInt16LE(local+28),payload=b.subarray(start,start+compressedSize),data=method===8?inflateRawSync(payload,{maxOutputLength:Math.max(1,size)}):payload;
    assert.equal(data.length,size);assert.equal(crc32(data),b.readUInt32LE(p+16));out.set(name,{data,payload,method,local:b.subarray(local,start+compressedSize)});p+=46+n+extra+comment;
  }
  return out;
}

export function wordParts({ jpeg, broken = true, textOnly = false, largeXml = false } = {}) {
  const types='<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="png" ContentType="image/png"/><Default Extension="jpg" ContentType="image/jpeg"/><Default Extension="svg" ContentType="image/svg+xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/><Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/><Override PartName="/word/header1.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.header+xml"/><Override PartName="/word/footer1.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.footer+xml"/></Types>';
  const rels=(rows)=>`<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">${rows.map(([id,type,target])=>`<Relationship Id="${id}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/${type}" Target="${target}"/>`).join('')}</Relationships>`;
  const drawing=(id,n)=>`<w:r><w:drawing><wp:inline><wp:extent cx="914400" cy="609600"/><wp:docPr id="${n}" name="Fixture ${n}"/><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic><pic:nvPicPr><pic:cNvPr id="0" name="Synthetic image"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="${id}"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="914400" cy="609600"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>`;
  const ns='xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture"';
  const xml=`<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document ${ns}><w:body><w:p><w:r><w:t>Picoli 文档回归：正文、表格、页眉页脚与重复引用保持不变。</w:t></w:r>${textOnly?'':drawing('rIdImage1',1)}</w:p><w:tbl><w:tblPr/><w:tblGrid><w:gridCol w:w="4000"/></w:tblGrid><w:tr><w:tc><w:tcPr/><w:p><w:r><w:t>同一张图的第二次引用</w:t></w:r>${textOnly?'':drawing('rIdImage1',2)}</w:p></w:tc></w:tr></w:tbl><w:sectPr><w:headerReference w:type="default" r:id="rIdHeader"/><w:footerReference w:type="default" r:id="rIdFooter"/><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr></w:body></w:document>`;
  const parts=[
    {name:'[Content_Types].xml',data:types},
    {name:'_rels/.rels',data:rels([['rId1','officeDocument','word/document.xml']])},
    {name:'word/document.xml',data:xml},
    {name:'word/_rels/document.xml.rels',data:rels([['rIdStyle','styles','styles.xml'],['rIdHeader','header','header1.xml'],['rIdFooter','footer','footer1.xml'],...(!textOnly?[['rIdImage1','image','media/photo-noise.png']]:[])])},
    {name:'word/styles.xml',data:'<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:style w:type="paragraph" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>'},
    {name:'word/header1.xml',data:`<w:hdr ${ns}><w:p><w:r><w:t>页眉 / HEADER</w:t></w:r>${textOnly?'':drawing('rIdImage1',3)}</w:p></w:hdr>`},
    {name:'word/_rels/header1.xml.rels',data:rels(textOnly?[]:[['rIdImage1','image','media/photo-noise.png']])},
    {name:'word/footer1.xml',data:`<w:ftr ${ns}><w:p><w:r><w:t>页脚 / FOOTER</w:t></w:r></w:p></w:ftr>`},
    {name:'customXml/item1.xml',data:largeXml?`<data>${'unchanged '.repeat(1024*1024)}</data>`:'<data>Metadata stays byte-exact</data>'},
  ];
  if(!textOnly){
    for(const f of syntheticPngs())parts.push({name:'word/media/'+f.id,data:f.input});
    if(jpeg)parts.push({name:'word/media/photo.jpg',data:jpeg});
    parts.push({name:'word/media/vector.svg',data:'<svg xmlns="http://www.w3.org/2000/svg"><path d="M0 0h20v20z"/></svg>'});
    if(broken)parts.push({name:'word/media/broken.png',data:'unsupported/broken media retained exactly'});
  }
  return parts;
}

export function wordFixture(options={}) { return new File([zipParts(wordParts(options),options)],'合成测试.docx'); }
