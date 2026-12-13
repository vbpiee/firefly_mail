import {readFile, writeFile} from 'node:fs/promises';
import {build} from '../desktop/node_modules/esbuild/lib/main.js';

const [output] = process.argv.slice(2);
if (!output) throw new Error('Usage: node distribution/build-verify.mjs OUTPUT');
const target = new URL('./verify.js', import.meta.url);
const {outputFiles} = await build({
  entryPoints: [target.pathname], bundle: true, minify: true, write: false, legalComments: 'inline',
});
const template = await readFile(new URL('./verify.html', import.meta.url), 'utf8');
const script = outputFiles[0].text;
if (/<\/script/i.test(script)) throw new Error('Unexpected closing script tag');
await writeFile(output, template.replace('<!-- INLINE_VERIFIER -->', () => '<script>\n' + script + '\n</script>'));
