/** What stays on the PC. The limits mirror apps/desktop (msd-diag logs.rs, msd-types paths.rs). */
const KEPT: ReadonlyArray<{ readonly data: string; readonly where: string; readonly howLong: string }> = [
  {
    data: "Transcript files you import, and the library built from them (text, timestamps, search index)",
    where: "%LOCALAPPDATA%\\MuteScrollDesktop on your PC, or the folder you moved it to",
    howLong: "Until you delete them in the app, or uninstall and choose to delete your libraries",
  },
  {
    data: "Questions you ask, answers and summaries the app writes, chatbots you create",
    where: "The same folder",
    howLong: "Until you clear or delete them in the app",
  },
  {
    data: "Settings, the list of connected assistants, and the connections log (time, tool name, and the length of the question an assistant sent, not its text)",
    where: "The same folder",
    howLong: "Until you delete them",
  },
  {
    data: "Downloaded models and the answer engine",
    where: "The same folder, the folder you chose for models, or the app's own folder",
    howLong: "Until you remove them or uninstall and choose to delete them",
  },
  {
    data: "Logs and crash reports",
    where: "logs, inside the same folder",
    howLong: "Logs: the last 7 daily files, up to 50 MB. Crash reports: the newest 20",
  },
  {
    data: "A random install number used only to stagger updates",
    where: "The same folder",
    howLong: "It is never sent",
  },
];

/** The MuteScroll Desktop section of the privacy page. The app's licence links to #desktop. */
export function DesktopPrivacy() {
  return (
    <section aria-labelledby="desktop">
      <h2 id="desktop">MuteScroll Desktop</h2>
      <p>
        MuteScroll Desktop is a free Windows app. It works on your PC. It does not have a MuteScroll account, it does not
        sign in, and it does not send your transcripts, questions or answers to MuteScroll.
      </p>
      <h3 id="desktop-kept">What stays on your PC</h3>
      <div className="table-scroll" role="region" aria-labelledby="desktop-kept" tabIndex={0}>
        <table className="data-table">
          <thead>
            <tr>
              <th scope="col">Data</th>
              <th scope="col">Where it is kept</th>
              <th scope="col">How long</th>
            </tr>
          </thead>
          <tbody>
            {KEPT.map((row) => (
              <tr key={row.data}>
                <td>{row.data}</td>
                <td>{row.where}</td>
                <td>{row.howLong}</td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
      <p>
        The answer model runs on your PC. Answers and summaries are made on your PC. Nothing is used to train a model.
      </p>
      <h3>What leaves your PC, and only when</h3>
      <ul>
        <li>
          <strong>Downloads.</strong> The installer is downloaded from GitHub. The app then downloads its models from
          Hugging Face, and its answer engine from GitHub when the installer did not bring it. Those sites see your IP
          address and the file requested, as for every download. They are not processors for MuteScroll; they act under
          their own terms. MuteScroll receives nothing from these downloads.
        </li>
        <li>
          <strong>Update check.</strong> Shortly after it starts and once a day, the app asks <code>mutescroll.xyz</code>{" "}
          whether a new version exists, and downloads a small signed list that can block faulty versions or components.
          If the website cannot be reached for more than 7 days, the app asks a copy on GitHub instead. New versions are
          downloaded from GitHub. These requests carry the app version, and no install number, account or library data.
          Our hosting provider, or GitHub, sees the IP address, as for every web request. You can turn the update check
          off in Settings.
        </li>
        <li>
          <strong>Assistants you connect.</strong> If you connect an assistant (for example Claude, Claude Code, Cursor,
          Codex or VS Code), the assistant asks the app for passages, and the app gives it the excerpts it asked for from
          the libraries you shared with it. The assistant and its provider then handle those excerpts under their own
          terms and privacy notice. The connection is local to your Windows user; the app does not open it to the
          network. You can disconnect an assistant at any time.
        </li>
        <li>
          <strong>Knowledge packs and copies.</strong> When you export a knowledge pack or copy passages, the app writes
          files or puts text on your clipboard. Where you upload or paste them is your choice, under that service&apos;s
          terms.
        </li>
        <li>
          <strong>Links.</strong> A link you open from the app opens in your browser. Links to this website carry nothing
          about you or your library.
        </li>
      </ul>
      <h3>What the app does not do</h3>
      <ul>
        <li>No telemetry, no analytics and no usage reporting.</li>
        <li>
          No crash or error reports are uploaded. Diagnostics files stay on your PC; Help opens the folder that holds
          them, and you decide what to do with them.
        </li>
        <li>No sign-in, no account import and no transcript sync.</li>
        <li>No remote answer service. Answers use the model on your PC.</li>
      </ul>
      <h3>Your rights over data in the app</h3>
      <p>
        The data the app keeps is on your PC and under your control: you can export it, delete it in the app, or delete
        the folder above. MuteScroll does not hold a copy, so it cannot look it up, correct it, or delete it for you. For
        questions, email the contact address at the top of this page.
      </p>
    </section>
  );
}
