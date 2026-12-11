import { SiteFooter, SiteHeader } from "../components/SiteChrome";
import { SITE } from "../site";

export function PrivacyPage() {
  return (
    <div className="page legal">
      <SiteHeader solid />
      <article className="legal-doc">
        <p className="eyebrow">Legal</p>
        <h1>Privacy Policy</h1>
        <p className="updated">Last updated: {SITE.updated}</p>

        <p>
          Recordify (“we”, “us”) is a desktop app that captures recent moments from your screen so you can save
          them as clips. This policy explains what information is involved when you use the app and this website.
        </p>

        <h2>1. Summary</h2>
        <ul>
          <li>Recording and saving clips works entirely on your computer by default.</li>
          <li>You do not need an account to use Recordify.</li>
          <li>
            Signing in with Google to upload to YouTube is optional. If you never sign in, no Google or YouTube
            account data is used.
          </li>
          <li>We do not sell your personal information.</li>
        </ul>

        <h2>2. Information processed on your device</h2>
        <p>When you use the Recordify desktop app, the following typically stays on your machine:</p>
        <ul>
          <li>
            <strong>Screen and audio capture buffers</strong> — temporary in-memory video/audio used for instant
            replay. These are not uploaded unless you explicitly start a YouTube upload.
          </li>
          <li>
            <strong>Saved clips</strong> — MP4 files written to a folder you choose (for example Movies/Recordify).
          </li>
          <li>
            <strong>App settings</strong> — preferences such as hotkey, buffer length, save folder, and whether to
            open YouTube Studio after upload, stored in a local settings file.
          </li>
          <li>
            <strong>Optional YouTube tokens</strong> — if you sign in, OAuth tokens are stored locally (for example
            in <code>youtube_tokens.json</code> under the app’s config directory) so you don’t have to sign in for
            every upload. You can sign out to delete them from the app’s point of view.
          </li>
        </ul>

        <h2>3. Optional Google / YouTube connection</h2>
        <p>
          If you choose <strong>Sign in with Google</strong>, Recordify opens Google’s sign-in flow and requests
          permission to upload videos you select and to read basic channel information (so we can show which
          channel is connected).
        </p>
        <p>When you upload a clip:</p>
        <ul>
          <li>The video file you chose (or a trimmed export) is sent to Google’s YouTube Data API.</li>
          <li>Metadata you enter in the app (title, description, tags, visibility) is sent with that upload.</li>
          <li>Google/YouTube process that content under their own terms and privacy policies.</li>
        </ul>
        <p>
          We do not receive your Google password. Access is via OAuth tokens issued by Google. You can revoke
          Recordify’s access in your Google Account permissions at any time, and sign out inside Recordify.
        </p>

        <h2>4. This website</h2>
        <p>
          The Recordify marketing site is hosted on Vercel. Like most websites, the host and your browser may
          process technical data such as IP address, user agent, and request logs needed to deliver the pages.
          We do not run a separate user accounts system on this site, and we do not use the site to collect screen
          recordings.
        </p>

        <h2>5. Analytics and advertising</h2>
        <p>
          The desktop app does not include third-party advertising SDKs. This website does not require an account.
          If we add optional analytics later, we will update this policy before doing so.
        </p>

        <h2>6. Children’s privacy</h2>
        <p>
          Recordify is not directed at children under 13 (or the equivalent minimum age in your country). Do not
          use optional YouTube upload features in a way that violates YouTube’s or Google’s child-safety and
          made-for-kids rules.
        </p>

        <h2>7. Data retention</h2>
        <ul>
          <li>Local clips and settings remain until you delete them or uninstall the app.</li>
          <li>OAuth tokens remain until you sign out or revoke access with Google.</li>
          <li>Videos you upload to YouTube are retained by YouTube according to your channel and Google’s policies.</li>
        </ul>

        <h2>8. Your choices</h2>
        <ul>
          <li>Use Recordify without signing in to Google.</li>
          <li>Decline or dismiss Google’s permission prompt.</li>
          <li>Sign out in Settings to clear local YouTube tokens.</li>
          <li>Revoke the app in your Google Account security settings.</li>
          <li>Delete clip files from your save folder at any time.</li>
        </ul>

        <h2>9. International users</h2>
        <p>
          If you use optional YouTube upload, your video and related metadata are transmitted to Google’s services,
          which may process data in the United States or other countries where Google operates.
        </p>

        <h2>10. Changes</h2>
        <p>
          We may update this policy as the product changes. The “Last updated” date at the top will change when we
          do. Continued use of the app or site after an update means you accept the revised policy.
        </p>

        <h2>11. Contact</h2>
        <p>
          Questions about privacy: <a href={`mailto:${SITE.supportEmail}`}>{SITE.supportEmail}</a>
          {" "}
          or open an issue on <a href={SITE.github}>GitHub</a>.
        </p>
      </article>
      <SiteFooter />
    </div>
  );
}
