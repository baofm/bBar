import assert from 'node:assert/strict'
import { hostTests } from './lib/test-files.mjs'
import { run } from './lib/run.mjs'

const tests = await hostTests()
assert.ok(tests.length, '未发现宿主测试文件')
console.log(await run(process.execPath, ['--test', ...tests]))
