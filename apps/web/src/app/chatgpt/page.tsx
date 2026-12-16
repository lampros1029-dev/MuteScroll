import type { Metadata } from "next";
import Link from "next/link";

import { CopyButton } from "../../components/copy-button";

/** The public listing. The private connection in the operator's own account has another id. */
const PLUGIN_URL = "https://chatgpt.com/plugins/plugin_asdk_app_6ad5f38852388191b278f7699ce0264a";

const PROMPT =
  "Transcribe this public video link. Keep the timestamps. Then list the names and numbers I should check against the audio.";

export const metadata: Metadata = {
  title: "MuteScroll in ChatGPT",
  description:
    "Add the MuteScroll plugin to ChatGPT, paste a public video link, and get a timestamped transcript in the chat.",
  alternates: { canonical: "/chatgpt" },
};

export default function ChatgptPage() {
  return (
    <div className="container page legal">
      <header className="page-head">
        <h1 className="display-small">MuteScroll in ChatGPT</h1>
        <p className="section-lede">
          Paste a public video link in the chat and get a timestamped transcript. MuteScroll reads a public video link
          when it can reach it. Other links get the one-time upload path.
        </p>
        <p>
          <a className="btn btn-primary btn-large" href={PLUGIN_URL}>
            Open the plugin in ChatGPT
          </a>
        </p>
      </header>

      <section aria-labelledby="add-plugin">
        <h2 id="add-plugin">Add it</h2>
        <ol>
          <li>Open the plugin page with the button above, or open Plugins in ChatGPT and search for MuteScroll.</li>
          <li>Select Install plugin, if shown.</li>
          <li>Select Connect, if prompted. If ChatGPT opens MuteScroll, sign in and allow the connection.</li>
          <li>Start a chat, paste the prompt below, and add your link at the end.</li>
        </ol>
      </section>

      <section aria-labelledby="first-prompt">
        <h2 id="first-prompt">First prompt</h2>
        <p className="endpoint-url">
          <code>{PROMPT}</code>
        </p>
        <p>
          <CopyButton label="Copy prompt" value={PROMPT} className="btn" />
        </p>
        <p>
          MuteScroll returns the transcript. ChatGPT writes the list. Check names and numbers before you publish.
        </p>
        <p>
          Is it a voice note, a meeting, or another recording you have as a file?{" "}
          <Link href="/try">Upload the audio or video file on this site</Link> and paste the transcript into ChatGPT.
        </p>
      </section>

      <section aria-labelledby="not-shown">
        <h2 id="not-shown">If you do not see the plugin</h2>
        <p>
          What you can install depends on your ChatGPT plan, workspace, and region. You can also{" "}
          <Link href="/try">transcribe on this site</Link> and paste the text into ChatGPT.
        </p>
        <p>MuteScroll is an independent product. It is not made by OpenAI.</p>
      </section>
    </div>
  );
}
