import { Link } from "react-router-dom";
import { SiteFooter, SiteHeader } from "../components/SiteChrome";
import { SITE } from "../site";

export function HomePage() {
  return (
    <div className="page home">
      <SiteHeader />

      <section className="hero" aria-label="Recordify">
        <div className="hero-stage" aria-hidden="true">
          <div className="hero-glow" />
          <div className="hero-grid" />
        </div>

        <div className="hero-copy">
          <p className="brand-lockup">{SITE.name}</p>
          <h1>Clip what just happened.</h1>
          <p className="lede">
            Instant replay for your desktop. Save the last few seconds as an MP4 — YouTube is optional.
          </p>
          <div className="hero-cta">
            <a className="btn primary" href={SITE.releases}>
              Download
            </a>
            <a className="btn ghost" href={SITE.github}>
              View source
            </a>
          </div>
        </div>

        <div className="hero-product" aria-hidden="true">
          <div className="hero-product-bar">
            <span />
            <span />
            <span />
          </div>
          <div className="hero-product-body">
            <div className="hero-timeline">
              <div className="hero-range" />
              <div className="hero-playhead" />
            </div>
            <div className="hero-meta">
              <strong>Clip ready</strong>
              <em>Last 30 seconds · local only</em>
            </div>
          </div>
        </div>
      </section>

      <section className="band" id="how">
        <h2>Local first. Cloud only if you want it.</h2>
        <p className="band-lede">
          Recordify buffers your screen on-device. Connecting YouTube is a separate, optional step inside the app —
          never required to capture or save clips.
        </p>
        <ol className="steps">
          <li>
            <strong>Buffer</strong>
            <span>Keeps the recent moments of your display in memory while you work or play.</span>
          </li>
          <li>
            <strong>Save</strong>
            <span>Hit the shortcut. An MP4 lands in your clips folder. Trim it in the built-in editor.</span>
          </li>
          <li>
            <strong>Optionally upload</strong>
            <span>
              Sign in with Google only when you choose to send a clip to YouTube, then finish polish in YouTube Studio.
            </span>
          </li>
        </ol>
      </section>

      <section className="band quiet" id="youtube">
        <h2>YouTube stays out of the way</h2>
        <p className="band-lede">
          No account is needed to use Recordify. If you sign in, Google asks for permission to upload videos you
          select. You can disconnect anytime in Settings.
        </p>
        <ul className="bullets">
          <li>Core capture and export never leave your machine</li>
          <li>Google sign-in is opt-in, from Settings or the upload sheet</li>
          <li>We don’t ask for your YouTube password — Google handles the login</li>
        </ul>
        <p className="legal-inline">
          Read the <Link to="/privacy">Privacy Policy</Link> and <Link to="/terms">Terms of Use</Link>.
        </p>
      </section>

      <section className="band cta-band">
        <h2>Get Recordify</h2>
        <p className="band-lede">macOS, Windows, and Linux installers are on GitHub Releases.</p>
        <a className="btn primary" href={SITE.releases}>
          Download latest release
        </a>
      </section>

      <SiteFooter />
    </div>
  );
}
