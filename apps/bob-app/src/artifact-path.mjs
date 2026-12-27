// Convert node-local references; authorization remains on the node host.
export function artifactPath(value){
 let path=String(value);
 if((path.startsWith('file:///')||path.startsWith('sandbox:'))&&!/[?#]/.test(path)){
  try{
   let raw=null;
   if(path.startsWith('file:///')){
    raw=path.slice(7);
   }else if(!path.startsWith('sandbox://')||path.startsWith('sandbox:///')){
    raw=path.startsWith('sandbox:///')?path.slice(10):path.slice(8);
   }
   if(raw!==null){
    let decoded=decodeURIComponent(raw);
    if(/^\/[A-Za-z]:\//.test(decoded))decoded=decoded.slice(1);
    const validLocal=decoded.startsWith('/')||/^[A-Za-z]:\//.test(decoded)||(path.startsWith('sandbox:')&&decoded.length>0&&!decoded.includes(':'));
    if(validLocal&&!/[\u0000\\]/.test(decoded))path=decoded;
   }
  }catch{}
 }
 return path.replace(/:\d+(?::\d+)?$/,'');
}
