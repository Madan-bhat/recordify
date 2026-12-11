import { Link } from "react-router-dom";
import { SITE } from "../site";

export function SiteHeader({ solid = false }: { solid?: boolean }) {
  return (
    <header className={`site-header ${solid ? "solid" : ""}`}>
      <Link to="/" className="brand-mark">
        <img src="/icon.png" alt="" width={28} height={28} />
        <span>{SITE.name}</span>
      </Link>
      <nav className="site-nav">
        <a href={SITE.releases}>Download</a>
        <Link to="/privacy">Privacy</Link>
        <Link to="/terms">Terms</Link>
      </nav>
    </header>
  );
}

export function SiteFooter() {
  return (
    <footer className="site-footer">
      <div className="footer-brand">
        <img src="/icon.png" alt="" width={22} height={22} />
        <span>{SITE.name}</span>
      </div>
      <p>Instant replay for your desktop. YouTube stays optional.</p>
      <div className="footer-links">
        <Link to="/privacy">Privacy Policy</Link>
        <Link to="/terms">Terms of Use</Link>
        <a href={SITE.github}>GitHub</a>
        <a href={SITE.releases}>Releases</a>
      </div>
      <p className="footer-copy">© {new Date().getFullYear()} Recordify</p>
    </footer>
  );
}
