[**@nymproject/mix-fetch**](../globals.md) • **Docs**

***

[@nymproject/mix-fetch](../globals.md) / mixGetUrl

# Function: mixGetUrl()

> **mixGetUrl**(`req`, `cancel`?): `Promise`\<[`EthersGetUrlResponse`](../interfaces/EthersGetUrlResponse.md)\>

An ethers v6 `getUrlFunc` that sends the request through the mixnet. Applies the
request's `timeout` and ethers' cancel signal; ethers itself handles redirects,
retries and throttling. The types are structural, so this package does not depend on ethers.

```ts
const request = new FetchRequest('https://bsc-dataseed.bnbchain.org');
request.getUrlFunc = mixGetUrl;
const provider = new JsonRpcProvider(request, 56, { staticNetwork: true });
```

Or, for every ethers request in the process: `FetchRequest.registerGetUrl(mixGetUrl)`.

## Parameters

• **req**: [`EthersFetchRequest`](../interfaces/EthersFetchRequest.md)

• **cancel?**: [`EthersCancelSignal`](../interfaces/EthersCancelSignal.md)

## Returns

`Promise`\<[`EthersGetUrlResponse`](../interfaces/EthersGetUrlResponse.md)\>

## Source

[mix-fetch/src/index.ts:91](https://github.com/nymtech/nym/blob/develop/sdk/typescript/packages/mix-fetch/src/index.ts#L91)
