import typescript from '@rollup/plugin-typescript';
import resolve from '@rollup/plugin-node-resolve';

const extensions = ['.js', '.ts'];

/**
 * Node bundle. smolmix-wasm's JS glue is bundled in; the .wasm ships as a
 * sibling file (scripts/build.sh copies it) and src/node.ts reads it with fs,
 * so there is no base64 inlining.
 */
export default {
  input: 'src/node.ts',
  output: {
    dir: 'dist/node',
    format: 'es',
  },
  external: [/^node:/, 'fake-indexeddb/auto'],
  plugins: [
    resolve({ extensions, preferBuiltins: true }),
    typescript({
      include: ['src/node.ts', 'src/api.ts', 'src/types.ts'],
      compilerOptions: {
        outDir: 'dist/node',
        declaration: false,
      },
    }),
  ],
};
