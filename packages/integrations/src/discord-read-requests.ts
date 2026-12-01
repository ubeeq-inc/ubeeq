import {createHash} from 'node:crypto';

/** Parse both Discord retry formats without hard-coding a provider quota. */
export function discordRetryAfterSeconds(response:Response,body:{retry_after?:unknown}={}):number|undefined{
 const header=response.headers.get('retry-after');
 const seconds=header===null?NaN:Number(header);
 const date=header&&Number.isNaN(seconds)?(Date.parse(header)-Date.now())/1000:NaN;
 const values=[seconds,date,typeof body.retry_after==='number'?body.retry_after:NaN].filter(value=>Number.isFinite(value)&&value>=0);
 return values.length?Math.max(...values):undefined;
}

type Dependencies={now?:()=>number;sleep?:(ms:number)=>Promise<void>;request?:(url:string,init:RequestInit)=>Promise<Response>};
async function rateLimitBody(response:Response):Promise<{retry_after?:number;global?:boolean}>{
 const reader=response.clone().body?.getReader();if(!reader)return {};
 let bytes=0,text='';const decoder=new TextDecoder();
 try{
  while(true){const chunk=await reader.read();if(chunk.done)break;bytes+=chunk.value.byteLength;if(bytes>16384){void reader.cancel().catch(()=>{});return {};}text+=decoder.decode(chunk.value,{stream:true});}
  const value=JSON.parse(text+decoder.decode());return value&&typeof value==='object'&&!Array.isArray(value)?value:{};
 }catch{return {};}
 finally{reader.releaseLock();}
}
/** Only reads are replayed here. Writes retain their durable delivery/reconciliation policy. */
export function createDiscordReadRequester(dependencies:Dependencies={}){
 const now=dependencies.now??Date.now,sleep=dependencies.sleep??(ms=>new Promise(resolve=>setTimeout(resolve,Math.min(ms,1000))));
 const request=dependencies.request??((url,init)=>fetch(url,init));
 const queues=new Map<string,Promise<void>>(),buckets=new Map<string,string>();
 const limits=new Map<string,{until:number;seen:number}>();
 const cooldown=(key:string,until:number)=>{const old=limits.get(key);limits.set(key,{until:Math.max(old?.until??0,until),seen:now()});};
 return async(url:string,init:RequestInit={}):Promise<Response>=>{
  const method=(init.method??'GET').toUpperCase();
  const send=()=>request(url,{...init,redirect:'error',signal:init.signal?AbortSignal.any([init.signal,AbortSignal.timeout(30000)]):AbortSignal.timeout(30000)});
  if(method!=='GET'&&method!=='HEAD')return send();
  const parsed=new URL(url),path=parsed.pathname.replace(/^\/api(?:\/v\d+)?/,'');
  const webhook=/^\/webhooks\/(\d+)\/([^/]+)/.exec(path);
  const credential=createHash('sha256').update(parsed.origin+'\n'+(new Headers(init.headers).get('authorization')??webhook?.[2]??'anonymous')).digest('hex');
  const major=/^\/(channels|guilds|webhooks)\/(\d+)/.exec(path);
  const lane=credential+':'+(major?major[1]+':'+major[2]:'other');
  const route=lane+':'+method+':'+path.replace(/(\/webhooks\/\d+\/)[^/]+/,'$1:token').replace(/\d{15,22}/g,':id');
  const global=credential+':global';
  // Idle entries can be discarded, but an active provider cooldown is never evicted.
  for(const [key,value] of limits)if(value.until<=now()&&value.seen<now()-300000)limits.delete(key);
  if(buckets.size>4096)for(const [key,value] of buckets)if(!queues.has(key.split(':GET:')[0])&&!queues.has(key.split(':HEAD:')[0])&&!limits.has(value))buckets.delete(key);
  const previous=queues.get(lane)??Promise.resolve();
  let release!:()=>void;const turn=new Promise<void>(resolve=>{release=resolve;});
  queues.set(lane,turn);
  try{
   await previous;
   const started=now();
   for(let attempt=0;;attempt++){
    if(init.signal?.aborted)throw init.signal.reason;
    const bucket=buckets.get(route)??route;
    let delay=Math.max(limits.get(bucket)?.until??0,limits.get(global)?.until??0)-now();
    while(delay>0){await sleep(delay);if(init.signal?.aborted)throw init.signal.reason;delay=Math.max(limits.get(bucket)?.until??0,limits.get(global)?.until??0)-now();}
    const response=await send();
    const bucketId=response.headers.get('x-ratelimit-bucket'),target=bucketId?lane+':bucket:'+bucketId:bucket;
    if(bucketId)buckets.set(route,target);
    const reset=Number(response.headers.get('x-ratelimit-reset-after'));
    const resetAt=Number(response.headers.get('x-ratelimit-reset'))*1000;
    if(response.headers.get('x-ratelimit-remaining')==='0'){
     const until=Number.isFinite(reset)&&reset>0?now()+reset*1000:Number.isFinite(resetAt)&&resetAt>now()?resetAt:0;
     if(until)cooldown(target,until+25);
    }
    if(response.status!==429)return response;
    const body=await rateLimitBody(response);
    const retryMs=(discordRetryAfterSeconds(response,body)??1)*1000+25;
    const retryTarget=body.global===true||response.headers.get('x-ratelimit-global')==='true'||response.headers.get('x-ratelimit-scope')==='global'?global:target;
    cooldown(retryTarget,now()+retryMs);
    // Long waits stay visible to the caller; ordinary short read limits recover inline.
    const retryWait=Math.max(limits.get(target)?.until??0,limits.get(global)?.until??0)-now();
    if(attempt>=3||now()-started+retryWait>10000)return response;
    await response.body?.cancel();
   }
  }finally{release();if(queues.get(lane)===turn)queues.delete(lane);}
 };
}
export const discordReadRequest=createDiscordReadRequester();

export class DiscordApiError extends Error {
  constructor(
    public readonly status: number,
    message: string,
    public readonly retryAfterSeconds?: number,
    public readonly code?: number,
  ) {
    super(message);
  }
}

export async function requestDiscordApi(
  baseUrl: string,
  path: string,
  init: RequestInit,
  transport: (url: string, init: RequestInit) => Promise<Response> = discordReadRequest,
): Promise<Response> {
  const response = await transport(baseUrl.replace(/\/$/, '') + path, init);
  if (response.ok) return response;

  const body = await response.json().catch(() => undefined) as {
    message?: string; retry_after?: number; code?: number;
  } | null | undefined;
  throw new DiscordApiError(
    response.status,
    body?.message || 'Discord request failed (' + response.status + ')',
    discordRetryAfterSeconds(response, body ?? {}),
    body?.code,
  );
}
