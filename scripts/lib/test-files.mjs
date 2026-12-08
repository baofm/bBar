import { readdir } from 'node:fs/promises'
import { join } from 'node:path'

export async function hostTests(directory = 'tests') {
  return (await readdir(directory, { withFileTypes: true }))
    .filter(entry => entry.isFile() && entry.name.endsWith('.test.mjs'))
    .map(entry => join(directory, entry.name))
    .sort()
}
