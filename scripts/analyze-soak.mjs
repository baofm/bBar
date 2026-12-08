import assert from 'node:assert/strict'
import { mkdir,readFile,writeFile } from 'node:fs/promises'
import { createHash } from 'node:crypto'
import { join,resolve } from 'node:path'
import { parseArgs } from 'node:util'

const {values,positionals}=parseArgs({allowPositionals:true,options:{partial:{type:'boolean',default:false}}})
assert.equal(positionals.length,1,'Usage: node scripts/analyze-soak.mjs <soak run directory> [--partial]')
const root=resolve(positionals[0])
const inputs=[]
async function read(relative,optional=false) {
  let bytes
  try {bytes=await readFile(join(root,relative))}
  catch(error){if(optional&&error.code==='ENOENT')return null;throw error}
  inputs.push({path:relative,bytes:bytes.length,sha256:createHash('sha256').update(bytes).digest('hex')})
  return bytes.toString('utf8')
}
async function json(relative,optional=false) {const value=await read(relative,optional);return value===null?null:JSON.parse(value)}
async function lines(relative) {
  let content=await read(relative)
  if(values.partial)content=content.slice(0,content.lastIndexOf('\n')+1)
  return content.split(/\r?\n/).filter(Boolean).map(line=>JSON.parse(line))
}
const samples=await lines('process-tree/process-tree.jsonl')
const rounds=await lines('task-rounds.jsonl')
const summary=await json('soak-summary.json',values.partial)
const final=await json('report.json',values.partial)
const monitoring=await json('process-tree/report.json',values.partial)
assert.ok(samples.length>0,'No complete process samples')
const times=samples.map(sample=>Date.parse(sample.time))
const gaps=times.slice(1).map((time,index)=>(time-times[index])/1000)
assert.ok(times.every(Number.isFinite)&&gaps.every(gap=>gap>0),'Sample timestamps must be valid and strictly increasing')
for(const sample of samples) {
  assert.equal(sample.processCount,sample.processes.length)
  assert.equal(new Set(sample.processes.map(process=>process.pid)).size,sample.processCount)
  for(const field of ['workingSetBytes','privateBytes','handles']) {
    assert.ok(sample.processes.every(process=>Number.isFinite(process[field])&&process[field]>=0))
    assert.equal(sample[field],sample.processes.reduce((sum,process)=>sum+process[field],0),`Invalid ${field} process-tree total`)
  }
}
const taskErrors=[]
for(const [index,round] of rounds.entries()) {
  if(round.round!==index+1)taskErrors.push(`Missing or reordered task round at ${index+1}`)
  if(round.state!==round.expected||!['completed','cancelled'].includes(round.state))taskErrors.push(`Unexpected terminal state at ${round.round}`)
  if(round.expected!==(index%2?'cancelled':'completed'))taskErrors.push(`Task alternation changed at ${round.round}`)
  if(!Number.isFinite(Date.parse(round.startedAt))||Date.parse(round.finishedAt)<Date.parse(round.startedAt))taskErrors.push(`Invalid timestamps at ${round.round}`)
  if(index&&Date.parse(round.startedAt)<Date.parse(rounds[index-1].finishedAt))taskErrors.push(`Task timestamps overlap at ${round.round}`)
}
if(new Set(rounds.map(round=>round.id)).size!==rounds.length)taskErrors.push('Task ids were reused')
if(new Set(rounds.map(round=>round.generation)).size>1)taskErrors.push('Helper generation changed during task phase')
const completed=rounds.filter(round=>round.state==='completed').length
const cancelled=rounds.filter(round=>round.state==='cancelled').length
const started=times[0]
const taskEnd=rounds.length?Date.parse(rounds.at(-1).finishedAt):null
const metrics=['workingSetBytes','privateBytes','handles','processCount','cpuPercent']
const observed=samples.map((sample,index)=>({...sample,elapsedHours:(times[index]-started)/3600000,cpuPercent:sample.processes.every(process=>process.cpuPercent===null)?null:sample.processes.reduce((sum,process)=>sum+(process.cpuPercent??0),0)}))
function statistics(values) {
  const sorted=values.filter(value=>value!==null).sort((a,b)=>a-b)
  if(!sorted.length)return null
  return {first:values.find(value=>value!==null),last:values.findLast(value=>value!==null),min:sorted[0],median:sorted.length%2?sorted[(sorted.length-1)/2]:(sorted[sorted.length/2-1]+sorted[sorted.length/2])/2,max:sorted.at(-1)}
}
function slope(rows,field) {
  const usable=rows.filter(row=>row[field]!==null)
  if(usable.length<2)return null
  const meanX=usable.reduce((sum,row)=>sum+row.elapsedHours,0)/usable.length
  const meanY=usable.reduce((sum,row)=>sum+row[field],0)/usable.length
  const denominator=usable.reduce((sum,row)=>sum+(row.elapsedHours-meanX)**2,0)
  return denominator?usable.reduce((sum,row)=>sum+(row.elapsedHours-meanX)*(row[field]-meanY),0)/denominator:null
}
const summarize=rows=>Object.fromEntries(metrics.map(field=>[field,{...statistics(rows.map(row=>row[field])),linearSlopePerHour:slope(rows,field)}]))
const hours=[]
for(const row of observed) {
  const hour=Math.floor(row.elapsedHours)
  if(!hours[hour])hours[hour]=[]
  hours[hour].push(row)
}
const idle=taskEnd===null?[]:observed.filter(row=>Date.parse(row.time)>taskEnd)
const grouped=new Map()
for(const row of observed)for(const process of row.processes) {
  const key=`${process.pid}:${process.name}`
  if(!grouped.has(key))grouped.set(key,[])
  grouped.get(key).push({...process,time:row.time,elapsedHours:row.elapsedHours,processCount:1})
}
const errors=[...taskErrors]
if(final?.checks.some(check=>check.status==='failed'))errors.push('Final runner report contains failed checks')
if(summary) {
  if(summary.rounds!==rounds.length||summary.completed!==completed||summary.cancelled!==cancelled)errors.push('Summary task counts do not match raw rounds')
  if(!summary.coverage.passed)errors.push('Runner coverage failed')
  if(summary.sampling.samples!==samples.length)errors.push('Summary sample count does not match raw samples')
}
if(monitoring?.endedEarly)errors.push('Process sampling ended early')
const finalCheck=final?.checks.find(check=>check.detail?.fullDuration===true)
const rawSamplingMinutes=monitoring?(Date.parse(monitoring.finishedAt)-Date.parse(monitoring.startedAt))/60000:null
const rawTaskMinutes=rounds.length?(taskEnd-Date.parse(rounds[0].startedAt))/60000:0
if(summary?.fullDuration&&(rawSamplingMinutes<480||rawTaskMinutes<60))errors.push('Full-duration flag contradicts raw sampling or task timestamps')
if(summary?.coverage&&samples.length<summary.coverage.sampling.minimumSamples)errors.push('Raw sample count is below the coverage minimum')
if(summary?.coverage&&gaps.some(gap=>gap>summary.coverage.sampling.allowedGapSeconds))errors.push('Raw sample gap exceeds the coverage maximum')
const fullDurationVerified=Boolean(summary?.fullDuration&&summary.requestedMinutes>=480&&summary.taskMinutes>=60&&summary.elapsedMinutes>=480&&rawSamplingMinutes>=480&&rawTaskMinutes>=60&&monitoring&&!monitoring.endedEarly&&finalCheck?.status==='passed'&&!errors.length)
const partial=values.partial&&(!summary||!final||!monitoring)
const status=errors.length?'failed':partial?'incomplete-snapshot':fullDurationVerified?'duration-verified-resource-review-required':'short-run-resource-review-required'
const analysis={generatedAt:new Date().toISOString(),sourceDirectory:root,status,inputs,build:final?.build??null,errors,
  scope:{samples:samples.length,firstSample:samples[0].time,lastSample:samples.at(-1).time,observedMinutes:(times.at(-1)-started)/60000,maximumSampleGapSeconds:gaps.length?Math.max(...gaps):0},
  tasks:{rounds:rounds.length,completed,cancelled,firstStartedAt:rounds[0]?.startedAt??null,lastFinishedAt:rounds.at(-1)?.finishedAt??null,observedMinutes:rawTaskMinutes},
  durationEvidence:{fullDurationVerified,rawSamplingMinutes,coverage:summary?.coverage??null,finalCleanupCheck:finalCheck??null},
  resources:summarize(observed),idleAfterTaskPhase:idle.length?{samples:idle.length,minutes:(Date.parse(idle.at(-1).time)-Date.parse(idle[0].time))/60000,resources:summarize(idle)}:null,
  hourly:hours.flatMap((rows,hour)=>rows?[{hour:hour+1,samples:rows.length,firstSample:rows[0].time,lastSample:rows.at(-1).time,resources:summarize(rows)}]:[]),
  processes:[...grouped.entries()].map(([key,rows])=>({key,pid:rows[0].pid,name:rows[0].name,samples:rows.length,firstSeen:rows[0].time,lastSeen:rows.at(-1).time,resources:summarize(rows),idlePrivateBytesSlopePerHour:taskEnd===null?null:slope(rows.filter(row=>Date.parse(row.time)>taskEnd),'privateBytes')})),
  limitations:['此文件只归纳原始采样和已完成的检查，不自动判定不存在持续增长或资源泄漏。完整时长通过后仍需审核增长、进程回收及测量干扰。','incomplete-snapshot只表示结束报告尚不齐全，不证明测试进程仍存活；运行状态需另外核对原执行句柄与进程。','工作集相加可能重复计算共享页；privateBytes是进程私有提交量，不等于私有驻留内存。CPU按逻辑处理器数归一化。','PID与名称是本采样文件已有的进程标识，原记录未保存每次进程启动时间及命令行，不对PID重用或浏览器子进程角色作额外断言。','线性斜率只描述样本趋势，不能单凭斜率把垃圾回收、缓存增长或CDP观测开销判定为产品泄漏。']}
const output=join(root,'analysis',`analysis-${Date.now()}`)
await mkdir(output,{recursive:true})
await writeFile(join(output,'report.json'),JSON.stringify(analysis,null,2)+'\n')
const mib=value=>(value/1048576).toFixed(2)
const decimal=value=>value===null?'—':value.toFixed(3)
const hourlyTable=['| 运行小时 | 样本数 | 工作集中位 MiB | 私有内存中位 MiB | 句柄中位 | 进程范围 | CPU中位 % |',
  '| --- | ---: | ---: | ---: | ---: | --- | ---: |',
  ...analysis.hourly.map(hour=>{const m=hour.resources;return `| ${hour.hour} | ${hour.samples} | ${mib(m.workingSetBytes.median)} | ${mib(m.privateBytes.median)} | ${m.handles.median} | ${m.processCount.min}–${m.processCount.max} | ${decimal(m.cpuPercent.median??null)} |`}),
].join('\n')
const processTable=['| PID | 进程 | 出现样本 | 空闲私有内存 MiB/小时 |',
  '| ---: | --- | ---: | ---: |',
  ...analysis.processes.map(process=>`| ${process.pid} | ${process.name} | ${process.samples} | ${process.idlePrivateBytesSlopePerHour===null?'—':mib(process.idlePrivateBytesSlopePerHour)} |`),
].join('\n')
const markdown=[`# 长测资源分析\n\n生成时间：${analysis.generatedAt}\n\n状态：${status}。完整时长和结束回收证据：${fullDurationVerified?'已取得，资源趋势仍需审阅':'尚不满足8小时验收'}。`,
  `当前文件包含${samples.length}个整树样本，覆盖${analysis.scope.observedMinutes.toFixed(2)}分钟；任务${rounds.length}轮（完成${completed}、取消${cancelled}）。`,
  hourlyTable,'任务结束后的每进程私有内存斜率，仅用于定位增长来源：',processTable,
  analysis.limitations.join('\n\n'),
  errors.length?'\n核对错误：\n\n'+errors.map(error=>`- ${error}`).join('\n'):'',
].join('\n\n')+'\n'
await writeFile(join(output,'report.md'),markdown)
console.log(JSON.stringify({status,fullDurationVerified,scope:analysis.scope,tasks:analysis.tasks,idleAfterTaskPhase:analysis.idleAfterTaskPhase,report:join(output,'report.json')}))
if(errors.length||(!values.partial&&!fullDurationVerified))process.exitCode=1
