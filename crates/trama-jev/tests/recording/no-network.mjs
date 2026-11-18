// Loaded before every recording: the original library must never reach the network.
const refuse = async (url) => { throw new Error(`network refused during recording: ${String(url)}`) }
globalThis.fetch = refuse
delete process.env.TYPESAFE_API_KEY
