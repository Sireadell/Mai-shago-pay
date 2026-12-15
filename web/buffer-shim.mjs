// Some of the SDK's dependencies expect Node's global Buffer.
import { Buffer } from 'buffer';
export { Buffer };
globalThis.Buffer = globalThis.Buffer ?? Buffer;
