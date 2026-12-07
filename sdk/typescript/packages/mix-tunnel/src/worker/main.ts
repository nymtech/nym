/* eslint-disable no-restricted-globals */
import * as Comlink from 'comlink';
import { createTunnelApi } from '../api';
import { EventKinds, LoadedEvent } from '../types';

const postMessageWithType = <E>(event: E) => self.postMessage(event);

export async function run() {
  Comlink.expose(createTunnelApi());
  postMessageWithType<LoadedEvent>({ kind: EventKinds.Loaded, args: { loaded: true } });
}
