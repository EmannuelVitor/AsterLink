/* As ilustrações são renderizadas como fotos comuns. Nenhum campo novo viaja pela rede. */
const Atelier=(()=>{
  const names=['Cosmonauta','Gato lunar','Coelho','Satélite','Foguete','Visitante'];
  const tints=['#ff9abc','#9ddfff','#c2abff','#73e7ca','#ffd28f','#ff977b'];
  const sets=[['Nebulosa',3,1,1,'stars'],['Supernova',2,2,2,'comets'],['Boreal',1,4,0,'aurora'],['Eclipse',4,3,3,'orbit']];
  const fxNames={none:'Nenhum',stars:'Estrelas',aurora:'Aurora',comets:'Cometas',orbit:'Órbita'};
  const cache=new Map();
  const sparkle=(x,y,size)=>'<path transform="translate('+x+' '+y+') scale('+size+')" fill="#fff5ff" stroke="none" d="M0-10Q1-1 8 0Q1 1 0 10Q-1 1-8 0Q-1-1 0-10"/>';
  function drawing(i,tint){
    const face='<ellipse cx="106" cy="136" rx="6" ry="10" fill="white"/><ellipse cx="160" cy="136" rx="6" ry="10" fill="white"/><path d="M126 149q7 8 14 0" stroke="#fff" stroke-width="4" fill="none"/><path d="M91 151h10m64 0h10" stroke="#ff9abd" stroke-width="7"/>';
    const helmet='<path d="M48 266q10-74 80-74t80 74" fill="url(#pearl)"/><path d="M86 262v-30h84v30" fill="#3b3466"/><path d="M101 241h28" stroke="white" stroke-width="6"/><path d="M60 143q-12-97 68-97t68 97" fill="#746ba6"/><rect x="26" y="111" width="204" height="55" rx="15" fill="'+tint+'"/><rect x="41" y="51" width="174" height="164" rx="78" fill="url(#pearl)"/><path d="M64 113q13-40 74-36t65 52q7 56-67 58t-72-74Z" fill="url(#visor)"/><path d="M80 111q10-18 37-20" fill="none" stroke="#f8eaff" stroke-opacity=".8" stroke-width="7"/><g stroke="none">'+face+sparkle(169,103,1.2)+'</g>';
    const figures=[
      '<path d="M66 78 53 36"/><circle cx="53" cy="35" r="10" fill="'+tint+'"/>'+helmet,
      '<path d="M50 116 48 42q1-15 54 26 32-8 54 1 49-41 50-24l-2 73q41 88-64 95T50 116Z" fill="url(#visor)"/><path d="m63 86-2-31 26 20m82-1 26-19-3 30" stroke="none" fill="'+tint+'"/><path d="M58 154 22 147m38 21-32 5m170-20 36-6m-36 20 33 8" stroke="white" stroke-width="4"/><g stroke="none">'+face+'<path d="M139 79q-23 9-6 26-20 0-17-17 4-15 23-9" fill="'+tint+'"/></g>',
      '<path d="M80 99Q29 18 73 15q30-1 45 72h22q9-80 45-71t-5 85" fill="url(#pearl)"/><path d="M75 41l21 49m82-49-20 49" stroke="'+tint+'" stroke-width="14"/><rect x="49" y="78" width="158" height="143" rx="68" fill="url(#pearl)"/><rect x="66" y="107" width="127" height="87" rx="43" fill="url(#visor)"/><g stroke="none" transform="translate(-4 9)">'+face+'</g>'+sparkle(180,86,1.6),
      '<g transform="rotate(-24 128 128)"><circle cx="128" cy="127" r="78" fill="url(#pearl)"/><path d="M57 102q75 21 144 0M73 174q56 14 110 0" stroke="'+tint+'" stroke-width="16" fill="none"/><path d="M49 110C-53 117 65 187 209 146Q269 118 207 110l-1 12Q253 148 54 135 15 129 49 121Z" fill="white" stroke-width="4"/></g><circle cx="65" cy="52" r="13" fill="'+tint+'"/>'+sparkle(198,68,2),
      '<g transform="rotate(36 128 128)"><path d="M99 174q29 124 58 0" fill="#ffd894"/><path d="M78 115q-40 25-26 85l34-28h84l34 28q13-60-26-85Z" fill="'+tint+'"/><path d="M128 22q-74 55-38 159h76q36-104-38-159Z" fill="url(#pearl)"/><circle cx="128" cy="106" r="27" fill="url(#visor)"/><path d="M98 60h60" stroke="'+tint+'" stroke-width="9"/>'+sparkle(123,98,1)+'</g>',
      '<path d="M93 81 65 43m98 38 28-38"/><circle cx="65" cy="43" r="11" fill="white"/><circle cx="191" cy="43" r="11" fill="white"/><path d="M45 134q4-74 83-74t83 74q3 42-23 64H68q-26-20-23-64Z" fill="url(#pearl)"/><g stroke="none"><g fill="#28234d"><ellipse cx="101" cy="115" rx="10" ry="17"/><ellipse cx="156" cy="115" rx="10" ry="17"/></g><path d="M120 130q8 8 16 0" stroke="#28234d" fill="none" stroke-width="5"/></g><ellipse cx="128" cy="180" rx="110" ry="36" fill="url(#visor)"/><path d="M59 179q69 21 138 0" stroke="'+tint+'" stroke-width="12" stroke-dasharray="1 22" fill="none"/>'
    ];
    return '<svg xmlns="http://www.w3.org/2000/svg" width="256" height="256" viewBox="0 0 256 256"><defs><linearGradient id="pearl" x2=".45" y2="1"><stop stop-color="white"/><stop offset=".45" stop-color="#fff2ff"/><stop offset="1" stop-color="'+tint+'"/></linearGradient><linearGradient id="visor" x2=".4" y2="1"><stop stop-color="#575095"/><stop offset=".62" stop-color="#171a3c"/><stop offset="1" stop-color="#56447c"/></linearGradient><linearGradient id="sky" x2=".35" y2="1"><stop stop-color="#312955"/><stop offset="1" stop-color="'+tint+'"/></linearGradient></defs><rect width="256" height="256" fill="url(#sky)"/>'+sparkle(40,84,.95)+sparkle(193,42,1.1)+sparkle(218,94,.63)+sparkle(41,190,.75)+sparkle(93,31,.6)+sparkle(191,216,.8)+'<g stroke="#1d1c44" stroke-width="7" stroke-linecap="round" stroke-linejoin="round">'+figures[i]+'</g></svg>';
  }
  function encode(canvas){
    for(const quality of [.91,.8,.67,.5]){
      const data=canvas.toDataURL('image/jpeg',quality).split(',')[1];
      if(data.length*.75<=95*1024)return data;
    }
    throw Error('Imagem grande demais');
  }
  function source(i,tint=i){return 'data:image/svg+xml;base64,'+btoa(drawing(i,tints[tint]))}
  async function avatar(i,tint=i){
    const key=i+':'+tint;
    if(!cache.has(key)){
      const image=new Image();image.src=source(i,tint);await image.decode();
      const canvas=document.createElement('canvas');canvas.width=canvas.height=256;
      canvas.getContext('2d').drawImage(image,0,0);cache.set(key,encode(canvas));
    }
    return cache.get(key);
  }
  function match(photo){return photo&&[...cache].find(([,data])=>data===photo)?.[0]}
  function effect(){try{const key=localStorage.getItem('aster:coverFX');if(Object.hasOwn(fxNames,key))return key}catch{}return 'stars'}
  function saveEffect(key){try{localStorage.setItem('aster:coverFX',key);return true}catch{return false}}
  function lightfield(){
    const layer=el('div',{class:'profile-lights','aria-hidden':'true'});
    for(let i=0;i<34;i++)layer.append(el('i',{style:'left:'+(3+(i*39.36)%94)+'%;top:'+(6+(i*27.21)%88)+'%;--delay:-'+(i*.73)+'s;--size:'+(i%5?2:10)+'px'}));
    return layer;
  }
  async function crop(file,apply){
    const image=await createImageBitmap(file);
    if(app.view!=='me'||closeModal){image.close();return}
    const canvas=el('canvas',{width:512,height:512,tabIndex:0,'aria-label':'Posicionar foto com o mouse ou as setas'});
    const pen=canvas.getContext('2d');
    const zoom=el('input',{type:'range',min:100,max:350,value:100,step:1,'aria-label':'Zoom da foto'});
    const readout=el('output');
    let x=0,y=0,drag;
    function draw(){
      const scale=512/Math.min(image.width,image.height)*Number(zoom.value)/100;
      const w=image.width*scale,h=image.height*scale;
      x=Math.max((512-w)/2,Math.min((w-512)/2,x));y=Math.max((512-h)/2,Math.min((h-512)/2,y));
      pen.fillStyle='#171d3a';pen.fillRect(0,0,512,512);pen.imageSmoothingQuality='high';
      pen.drawImage(image,(512-w)/2+x,(512-h)/2+y,w,h);
      readout.textContent=zoom.value+'%';
    }
    zoom.oninput=draw;
    canvas.onpointerdown=e=>{canvas.setPointerCapture(e.pointerId);drag=[e.clientX-x*canvas.clientWidth/512,e.clientY-y*canvas.clientWidth/512]};
    canvas.onpointermove=e=>{if(!drag||!canvas.hasPointerCapture(e.pointerId))return;
      x=(e.clientX-drag[0])*512/canvas.clientWidth;y=(e.clientY-drag[1])*512/canvas.clientWidth;draw()};
    canvas.onlostpointercapture=()=>drag=null;
    canvas.onkeydown=e=>{const move={ArrowLeft:[-1,0],ArrowRight:[1,0],ArrowUp:[0,-1],ArrowDown:[0,1]}[e.key];if(move){e.preventDefault();e.stopPropagation();x+=move[0]*8;y+=move[1]*8;draw()}};
    draw();
    const panel=el('div',{class:'photo-crop'},canvas,el('p',{},'Arraste a foto ou use as setas para ajustar.'),el('div',{},'Zoom',zoom,readout));
    modal('Enquadrar foto',panel,close=>[
      button('Centralizar',()=>{x=y=0;zoom.value=100;draw()},'ghost'),
      button('Cancelar',close,'ghost'),
      button('Usar foto',()=>{
        const out=document.createElement('canvas');out.width=out.height=256;
        out.getContext('2d').drawImage(canvas,0,0,256,256);apply(encode(out));close();
      },'primary')]);
    const observer=new MutationObserver(()=>{if(!panel.isConnected){image.close();observer.disconnect()}});
    observer.observe(modalRoot,{childList:true});
  }
  return {names,tints,sets,fxNames,source,avatar,match,effect,saveEffect,lightfield,crop};
})();
