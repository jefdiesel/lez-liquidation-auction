// The local chain's sequencer as another node far away would answer: every answer takes a while,
// and its last block can be some blocks behind. Only the number of the last block is an old one,
// the accounts are not.
//
//     node far-node.mjs <port> <sequencer's port> <settings file>
//
// The file holds {"behind": <blocks>, "delay": <milliseconds>} and is read for every request.
import { createServer } from "node:http";
import { readFileSync } from "node:fs";

const [port, sequencer, file] = process.argv.slice(2);
const settings = () => {
  try {
    return { behind: 0, delay: 0, ...JSON.parse(readFileSync(file, "utf8")) };
  } catch {
    return { behind: 0, delay: 0 };
  }
};

createServer((request, response) => {
  const parts = [];
  request.on("data", (part) => parts.push(part));
  request.on("end", async () => {
    const { behind, delay } = settings();
    const body = Buffer.concat(parts);
    await new Promise((done) => setTimeout(done, delay));
    try {
      const reply = await fetch(`http://127.0.0.1:${sequencer}`, { method: "POST", headers: { "content-type": "application/json" }, body });
      let text = await reply.text();
      if (behind > 0 && body.includes('"getLastBlockId"')) {
        const answer = JSON.parse(text);
        answer.result = Math.max(1, answer.result - behind);
        text = JSON.stringify(answer);
      }
      response.writeHead(reply.status, { "content-type": "application/json" }).end(text);
    } catch {
      response.destroy();
    }
  });
}).listen(Number(port), "127.0.0.1");
