<script setup>
import {imageThumbnail} from '../persistent-preview-cache.mjs';
import {artifactPath} from '../artifact-path.mjs';
import {ref,inject,onMounted,onUnmounted,nextTick} from 'vue';
import {captureReaderAnchor,restoreReaderAnchor} from '../reader-anchor.mjs';
import {useI18n} from 'vue-i18n';
const props=defineProps({path:String,label:String,messageSequence:{type:Number,default:null}});const {t}=useI18n();
const service=inject('dshArtifacts',null),open=inject('dshOpenFile');
const element=ref(null),state=ref('idle'),url=ref('');let observer,alive=true,visible=false;
let anchor=null;
async function imageReady(){await nextTick();restoreReaderAnchor(anchor);anchor=null}
const normalizedPath=artifactPath(props.path);
const image=/\.(png|jpe?g|webp)(?::\d+(?::\d+)?)?$/i.test(normalizedPath);
const extLabel=(normalizedPath.split(/[?#]/)[0].match(/\.([a-z0-9]+)$/i)?.[1]||'FILE').toUpperCase().slice(0,5);
const supported=/\.(png|jpe?g|webp|svg|pdf|docx?|xlsx?|pptx?|html?|md|txt|json|ya?ml|csv|tsv|log|toml|ini|cfg|xml|py|js|mjs|cjs|ts|tsx|jsx|vue|rs|go|c|cpp|h|hpp|sh|ps1|sql)(?::\d+(?::\d+)?)?$/i.test(normalizedPath);
onMounted(()=>{if(!service||!supported)return;observer=new IntersectionObserver(entries=>{visible=entries[0].isIntersecting;if(visible&&state.value==='idle')service.enqueue({element:element.value,visible:()=>alive&&visible,run:async()=>{
 if(!alive||!visible)return;state.value='loading';try{if(image&&service.peek){const saved=await service.peek(props.path,props.messageSequence);if(saved&&alive){anchor=captureReaderAnchor(element.value?.closest('.dsh-reader'));url.value=await imageThumbnail(saved);}}const f=await service.get(props.path,props.messageSequence);if(!alive)return;
 if(image){anchor=captureReaderAnchor(element.value?.closest('.dsh-reader'));url.value=await imageThumbnail(f);}state.value='ready';
 }catch{if(alive)state.value='failed';}
 }});},{root:element.value.closest('.dsh-reader'),rootMargin:'120px'});observer.observe(element.value);});
onUnmounted(()=>{alive=false;observer?.disconnect();if(url.value.startsWith('blob:'))URL.revokeObjectURL(url.value)});
</script>
<template><button ref="element" type="button" class="artifact-link" :class="{image,loading:state==='loading'}" @click="open(path,messageSequence)"><img v-if="url" :src="url" :alt="label" @load="imageReady"/><span v-if="!image" class="artifact-ext" aria-hidden="true">{{ extLabel }}</span><span class="artifact-meta"><span class="artifact-label">{{ label }}</span><small v-if="supported && (image || state==='loading' || state==='failed')">{{ t(state==='loading'?'artifactPreparing':state==='ready'?'artifactReady':state==='failed'?'artifactRetry':'artifactOpen') }}</small></span></button></template>
<style scoped>
.artifact-link{display:inline-flex;align-items:center;gap:8px;max-width:100%;text-align:left;background:var(--bg-secondary);border:1px solid var(--border-color);border-radius:var(--radius-md);padding:5px 10px;color:var(--text-primary);overflow-wrap:anywhere;position:relative;cursor:pointer;vertical-align:middle;margin:2px 4px 2px 0;transition:border-color .14s ease,background .14s ease}
.artifact-link:hover{border-color:color-mix(in srgb,var(--text-primary) 28%,var(--border-color));background:var(--bg-tertiary)}
.artifact-ext{font-family:ui-monospace,SFMono-Regular,Menlo,Consolas,monospace;font-size:10.5px;font-weight:600;letter-spacing:.03em;color:var(--text-secondary);background:var(--bg-primary);border:1px solid color-mix(in srgb,var(--border-color) 80%,transparent);border-radius:4px;padding:1px 5px;line-height:1.35;flex-shrink:0}
.artifact-meta{display:flex;flex-direction:column;gap:2px;min-width:0}
.artifact-label{color:var(--text-primary);font-size:var(--text-sm);font-weight:450;overflow-wrap:anywhere}
.artifact-link:not(.image) .artifact-meta{flex-direction:row;align-items:center;gap:6px}
.artifact-link:not(.image) .artifact-label{color:var(--text-primary)}
.artifact-link.image{display:flex;flex-direction:column;align-items:stretch;width:min(100%,440px);padding:0;gap:0;margin:10px 0;border-radius:var(--radius-card);overflow:hidden;border:1px solid var(--border-color);background:var(--bg-secondary)}
.artifact-link.image .artifact-meta{padding:8px 12px;flex-direction:row;align-items:center;justify-content:space-between}
.artifact-link img{display:block;width:100%;max-height:280px;object-fit:cover;border-radius:0}
.artifact-link small{color:var(--text-secondary);font-size:var(--text-2xs);flex-shrink:0}
.artifact-link.loading{background:var(--bg-tertiary)}
</style>
