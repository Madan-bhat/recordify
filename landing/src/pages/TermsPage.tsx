import { Link } from "react-router-dom";
import { SiteFooter, SiteHeader } from "../components/SiteChrome";
import { SITE } from "../site";

export function TermsPage() {
  return (
    <div className="page legal">
      <SiteHeader solid />
      <article className="legal-doc">
        <p className="eyebrow">Legal</p>
        <h1>Terms of Use</h1>
        <p className="updated">Last updated: {SITE.updated}</p>

        <p>
          These Terms of Use (“Terms”) govern your use of the Recordify desktop application and the Recordify
          website at {SITE.url} (together, the “Services”). By downloading, installing, or using Recordify, or by
          using this website, you agree to these Terms.
        </p>

        <h2>1. What Recordify is</h2>
        <p>
          Recordify is software that can keep a short buffer of your screen (and optionally system or microphone
          audio) and let you save that buffer as a video file. An optional feature lets you sign in with Google and
          upload a clip you choose to YouTube, then open YouTube Studio to edit further.
        </p>

        <h2>2. Eligibility</h2>
        <p>
          You must be able to form a binding contract in your jurisdiction and comply with Google’s and YouTube’s
          terms if you use the optional upload feature. If you use Recordify on behalf of an organization, you
          represent that you have authority to bind that organization.
        </p>

        <h2>3. License</h2>
        <p>
          Subject to these Terms, we grant you a personal, non-exclusive, non-transferable license to install and
          use Recordify on devices you own or control. Source code may also be available under the license published
          in the project repository; if there is a conflict between an open-source license file in the repository and
          these Terms for binary distributions we publish, the repository license controls for the source, and these
          Terms describe acceptable use of the published app and site.
        </p>

        <h2>4. Your responsibilities</h2>
        <ul>
          <li>You are responsible for complying with local laws regarding screen recording and audio capture.</li>
          <li>Obtain any consents required before recording other people or content you do not own.</li>
          <li>
            If you upload to YouTube, you are solely responsible for the content, titles, descriptions, tags, and
            visibility you choose, and for complying with YouTube’s Terms of Service, Community Guidelines, and
            copyright rules.
          </li>
          <li>Do not misuse the Services to infringe others’ rights, distribute malware, or attempt to disrupt APIs.</li>
        </ul>

        <h2>5. Optional Google / YouTube features</h2>
        <p>
          Signing in with Google is optional. Core capture and local save features do not require it. When you
          connect YouTube:
        </p>
        <ul>
          <li>You authorize Recordify to use Google OAuth tokens to upload videos you explicitly submit.</li>
          <li>Google and YouTube are third-party services; their terms and privacy policies apply to that use.</li>
          <li>We are not responsible for YouTube’s availability, moderation decisions, or account actions.</li>
          <li>You may disconnect at any time in the app or by revoking access in your Google Account.</li>
        </ul>

        <h2>6. Intellectual property</h2>
        <p>
          Recordify branding, this website’s design, and our software (except third-party components) are owned by
          us or our licensors. Clips you create remain yours, subject to the rights of any third-party content
          appearing in them and any platform terms if you upload elsewhere.
        </p>

        <h2>7. Disclaimer of warranties</h2>
        <p>
          THE SERVICES ARE PROVIDED “AS IS” AND “AS AVAILABLE,” WITHOUT WARRANTIES OF ANY KIND, WHETHER EXPRESS,
          IMPLIED, OR STATUTORY, INCLUDING MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE, AND NON-INFRINGEMENT.
          We do not warrant that capture, encoding, upload, or Studio integration will be uninterrupted or
          error-free on every device or OS version.
        </p>

        <h2>8. Limitation of liability</h2>
        <p>
          TO THE MAXIMUM EXTENT PERMITTED BY LAW, WE WILL NOT BE LIABLE FOR ANY INDIRECT, INCIDENTAL, SPECIAL,
          CONSEQUENTIAL, OR PUNITIVE DAMAGES, OR ANY LOSS OF DATA, PROFITS, OR GOODWILL, ARISING FROM YOUR USE OF
          THE SERVICES. OUR TOTAL LIABILITY FOR ANY CLAIM RELATING TO THE SERVICES WILL NOT EXCEED THE GREATER OF
          (A) THE AMOUNT YOU PAID US FOR THE APP IN THE TWELVE MONTHS BEFORE THE CLAIM OR (B) USD $50.
        </p>

        <h2>9. Indemnity</h2>
        <p>
          You agree to defend and indemnify us against claims arising from your recordings, uploads, or violation of
          these Terms or third-party rights (including copyright claims related to content you upload to YouTube).
        </p>

        <h2>10. Privacy</h2>
        <p>
          Our <Link to="/privacy">Privacy Policy</Link> explains how information is handled, including optional
          Google sign-in. By using the Services, you also acknowledge that policy.
        </p>

        <h2>11. Changes and termination</h2>
        <p>
          We may update these Terms or discontinue features. Material changes will be reflected by the “Last
          updated” date. We may suspend access to optional online features if needed to protect the Services or
          comply with law. You may stop using Recordify at any time by uninstalling it.
        </p>

        <h2>12. Governing law</h2>
        <p>
          These Terms are governed by the laws applicable in the jurisdiction where the project maintainers
          primarily operate, without regard to conflict-of-law rules, unless mandatory consumer protections in your
          country provide otherwise.
        </p>

        <h2>13. Contact</h2>
        <p>
          Questions about these Terms: <a href={`mailto:${SITE.supportEmail}`}>{SITE.supportEmail}</a>
          {" "}
          or <a href={SITE.github}>GitHub</a>.
        </p>
      </article>
      <SiteFooter />
    </div>
  );
}
