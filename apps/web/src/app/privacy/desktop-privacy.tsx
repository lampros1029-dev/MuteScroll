/** The MuteScroll Desktop section of the privacy page. The app's licence links to #desktop. */
export function DesktopPrivacy() {
  return (
    <section aria-labelledby="desktop">
      <h2 id="desktop">MuteScroll Desktop</h2>
      <p>
        MuteScroll Desktop is a free Windows app. It has no account and no telemetry. Your transcripts, questions,
        answers and logs stay on your PC, and you can delete them there. They are not sent to MuteScroll. The app
        connects to the internet only for these:
      </p>
      <ul>
        <li>
          <strong>Update check.</strong> Shortly after it starts and once a day, the app asks this website, or a copy on
          GitHub when the website cannot be reached for days, for a new version and for a signed list of blocked versions.
          The request carries the app version. Our hosting provider, or GitHub, sees your IP address, as for every web
          request. We use this only to keep the app up to date and safe. You can turn the check off in Settings.
        </li>
        <li>
          <strong>Downloads.</strong> The app, its updates and its answer engine come from GitHub, and its models come from
          Hugging Face. Those sites see your IP address and handle it under their own terms.
        </li>
        <li>
          <strong>Assistants you connect.</strong> An assistant you connect receives the excerpts it asks for from the
          libraries you share with it, and handles them under its own terms.
        </li>
      </ul>
    </section>
  );
}
