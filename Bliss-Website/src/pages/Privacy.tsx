import { Link } from "react-router-dom";
import { Download, ArrowRight } from "lucide-react";
import { Container, Section, Button, button } from "@/components/ui";
import { Reveal } from "@/components/Reveal";
import { PageHero } from "@/components/layout/PageHero";
import { useDownload } from "@/components/download/DownloadProvider";
import {
  LegalIntro,
  LegalSections,
  MailLink,
  type LegalSection,
} from "@/components/legal/LegalDoc";

const LAST_UPDATED = "30 October 2026";

const INTRO: string[] = [
  `BlissWork is offered or planned for use internationally. This Privacy Policy explains how AEIV Global Private Limited (“AEIV Global”, “we”, “us”, or “our”), a company incorporated in India, handles personal data when you use BlissWork — including its web application, desktop applications, mobile applications where offered, and related services (the “Service”).`,
  `The information processed and who can access it depend in part on whether your organisation uses a customer-hosted installation or an AEIV-hosted installation, and on the integrations and configuration chosen for that installation. This Policy should be read together with any applicable customer agreement, data-processing addendum (“DPA”), terms of service, and in-product notices; where a customer agreement governs workspace data, that agreement may further define each party's responsibilities.`,
  `By creating an account or using the Service, you agree to the practices described in this Policy. If you do not agree, please do not use the Service.`,
];

const SECTIONS: LegalSection[] = [
  {
    n: 1,
    title: "Who we are and our role",
    body: [
      {
        type: "p",
        text: `AEIV Global Private Limited is the company responsible for operating and supporting BlissWork.`,
      },
      {
        type: "p",
        text: `The roles of AEIV Global and your organisation depend on the service arrangement and applicable law. For account registration, AEIV Global communications, and billing or service-administration information that AEIV Global determines how to process, we may act as the relevant controller or Data Fiduciary. For workspace content your organisation places in BlissWork, your organisation may determine the purposes and means of processing, while AEIV Global processes that data to provide the software or hosting service. The actual allocation of responsibilities is set out in the applicable customer agreement and DPA — it is not determined solely by where a server is located.`,
      },
      {
        type: "group",
        heading: "Customer-hosted installations",
        items: [
          `Your organisation hosts the software and its data on infrastructure it controls.`,
          `AEIV Global does not have standing access by default under the intended support model. When support is needed, your organisation provides access for that support work, and depending on the access granted, our support personnel may be able to see personal data in that installation.`,
        ],
      },
      {
        type: "group",
        heading: "AEIV-hosted installations",
        items: [
          `AEIV Global operates the hosting environment and processes data as part of providing and maintaining the Service.`,
          `Operational and administrative access may be necessary for service delivery, security, troubleshooting, and incident response, governed by appropriate permissions and procedures.`,
        ],
      },
      { type: "p", text: `Business customers may contact us to discuss a DPA.` },
    ],
  },
  {
    n: 2,
    title: "Information the Service may process",
    body: [
      {
        type: "p",
        text: `The information processed depends on the features your organisation uses and its deployment configuration. Categories may include:`,
      },
      {
        type: "group",
        heading: "a) Account and profile information",
        items: [
          `Name, display name, username, and email address.`,
          `Authentication credentials and related security information. Passwords are stored as password hashes, not plaintext.`,
          `Account identifiers, preferences, roles, and workspace memberships.`,
          `Security-check and authentication-flow information, such as CAPTCHA responses where a challenge is presented, and multi-factor authentication (MFA) enrolment or verification information where enabled.`,
        ],
      },
      {
        type: "group",
        heading: "b) Organisation and invitation information",
        items: [
          `Organisation name and identifiers, membership and role information, and invitation status.`,
          `Invitee email addresses and role information supplied to send invitations. You confirm that you have a proper basis to share that person's email address with us.`,
        ],
      },
      {
        type: "group",
        heading: "c) Collaboration content",
        items: [
          `Direct messages, channel messages, conversation membership, comments, tasks, projects, deadlines, read or delivery state, and related metadata.`,
          `Mail-style messages, drafts, mailbox folders, and related metadata, including deleted-item and restore state.`,
          `Attachments, uploaded files, generated media, and other content you or your colleagues choose to share.`,
          `Meeting information, participants, call signalling and lifecycle metadata, call chat and notes, and recordings where recording functionality is enabled and used.`,
          `Reports and analytics generated from workspace, task, member, or activity information, where those features are available.`,
        ],
      },
      {
        type: "group",
        heading: "d) Presence, activity, and telemetry",
        items: [
          `Online or connection status and service events needed to operate and secure the Service.`,
          `Server-side events relating to sign-ins and actions involving messages, tasks, and other features.`,
          `Depending on the client and deployment configuration, activity records may include foreground application names, timestamps, durations, operating-system idle/active information, and other activity metadata. On Windows desktop, while you are signed in, this can include periodic sampling of the foreground application and operating-system idle-time information. We do not collect window titles, keystrokes, screen contents, or browsing history through this feature.`,
          `Attachment open/download events and other operational events may be recorded.`,
          `Activity data may be visible to workspace administrators. Ordinary members are intended to be able to view only their own activity records; visibility can depend on role, configuration, and your organisation's policy. See Section 5.`,
        ],
      },
      {
        type: "group",
        heading: "e) Technical, diagnostic, and security information",
        items: [
          `IP address, timestamps, browser/device and application information, request logs, error details, and operational metrics.`,
          `Authentication/session data (including an essential authentication cookie used to keep you signed in), audit records, and records of account or administrative actions.`,
          `Network, service-health, and incident information generated by the deployment.`,
        ],
      },
      {
        type: "group",
        heading: "f) Location information",
        items: [
          `If location-sharing, maps, reverse-geocoding, static map, or geolocation features are used, the Service may process coordinates, approximate location, public IP address, or related location-request information.`,
        ],
      },
      {
        type: "group",
        heading: "g) Integration information",
        items: [
          `Connected-account identifiers, OAuth tokens and permissions, provider configuration, and data necessary to carry out an integration you or your organisation enables.`,
          `Content you choose to send to an external integration, such as a message sent to a Slack or Microsoft Teams destination.`,
        ],
      },
      {
        type: "group",
        heading: "h) Billing, credits, and transaction information",
        items: [
          `Organisation billing information, including organisation identifiers, purchase/order records, credit balances or movements, amounts, currency, transaction references, billing status, and relevant timestamps.`,
          `Information about administrator-initiated credit purchases and membership changes that affect credit consumption or renewal calculations.`,
          `Limited billing/contact and payment-status information needed to reconcile purchases, apply credits, process renewals, manage insufficient-credit or grace-period states, prevent duplicate processing, provide receipts or support, and maintain accounting/audit records. Payment card and other payment credentials are processed by our configured payment provider rather than stored by BlissWork as full payment credentials.`,
        ],
      },
      {
        type: "group",
        heading: "i) Support communications",
        items: [
          `Information you or your organisation provides when requesting support, plus relevant diagnostics or records made available during an authorised support session.`,
        ],
      },
      {
        type: "p",
        text: `The precise data categories depend on the enabled features, configuration, and deployment. We do not collect special categories of sensitive data, and organisations should configure optional integrations only where they have an appropriate basis to do so.`,
      },
    ],
  },
  {
    n: 3,
    title: "How we use your information and legal bases",
    body: [
      { type: "p", text: `We may process information to:` },
      {
        type: "ul",
        items: [
          `Create and administer accounts, authenticate users, and manage organisation membership`,
          `Provide collaboration, messaging, task, meeting, file, and notification functionality`,
          `Operate, maintain, troubleshoot, and secure the Service`,
          `Record activity and audit events where the relevant feature is enabled`,
          `Generate reports and analytics for supported workspace, task, member, and activity scopes`,
          `Investigate suspected fraud, abuse, security incidents, or service failures`,
          `Respond to support requests and communicate service or security notices`,
          `Operate optional integrations, maps, email, billing, backup, monitoring, and update features selected for the deployment`,
          `Administer the credit-based billing model, including recording credit purchases, applying credits, calculating renewals, handling payment confirmations or failures, and reconciling billing records`,
          `Meet legal obligations, enforce agreements, and establish or defend legal claims`,
          `Improve service reliability and diagnose technical problems`,
        ],
      },
      {
        type: "p",
        text: `We do not intend to sell personal data or use it for targeted advertising, and we do not use your messages, files, or other business content to train artificial intelligence or machine-learning models. If we introduce AI-powered features in the future, we will update this Policy and, where required, obtain your consent before doing so.`,
      },
      {
        type: "p",
        text: `The legal basis for processing depends on the applicable law, the purpose, and whether AEIV Global or your organisation determines the processing. Where the GDPR / UK GDPR applies, our legal bases are typically performance of a contract, legitimate interests, consent (which you may withdraw at any time), and compliance with a legal obligation. Under India's DPDP Act, we process personal data based on your consent or for legitimate uses as permitted by law. This Policy does not itself establish that every processing activity is lawful; where consent is required, it is obtained and managed as required by applicable law.`,
      },
    ],
  },
  {
    n: 4,
    title: "Cookies",
    body: [
      {
        type: "p",
        text: `BlissWork uses an essential authentication cookie to keep you securely signed in. Because it is strictly necessary to the Service, it does not require consent under applicable law. We do not use advertising or social-media tracking cookies. Our repository review did not identify a third-party analytics or error-reporting SDK in the inspected application code, but production configuration can vary by deployment.`,
      },
    ],
  },
  {
    n: 5,
    title: "Activity monitoring and workspace visibility",
    body: [
      {
        type: "p",
        text: `BlissWork includes activity-recording and monitoring functionality. Depending on the client and deployment, this can include operational activity events and, on Windows desktop, information such as the foreground application name and idle/active durations.`,
      },
      {
        type: "p",
        text: `Workspace administrators can view other members' activity records. Ordinary members are intended to be able to view only their own activity records. A workspace administrator's role does not, by itself, grant access to read members' private messages or open their attachments — access to private communications remains governed by the product's permissions and applicable agreements.`,
      },
      {
        type: "p",
        text: `Activity records can reveal patterns of application use and work behaviour. Organisations using BlissWork are responsible for configuring and using monitoring features lawfully and for providing any notices or obtaining any permissions required of them. AEIV Global separately assesses its own obligations for the activity processing it performs.`,
      },
      {
        type: "p",
        text: `Whether and under what conditions activity monitoring may be used for people under 18 is under legal review; our product's intended audience and age-assurance approach have not been finalised for this purpose. See Section 13.`,
      },
    ],
  },
  {
    n: 6,
    title: "Hosting, data location, and self-hosted deployments",
    body: [
      {
        type: "p",
        text: `BlissWork may be deployed on infrastructure operated by your organisation or hosted by AEIV Global.`,
      },
      {
        type: "group",
        heading: "Customer-hosted installations",
        items: [
          `The intended model is for your organisation's data to be stored on its own infrastructure, with AEIV Global support access provided by your organisation when support is required, rather than being continuously available by default.`,
          `Data may nevertheless be transmitted outside your infrastructure if the installation uses external endpoints, integrations, email relays, object storage, offsite backups, monitoring destinations, certificate services, or other external providers. A self-hosted database alone does not guarantee that all application traffic stays within your environment — some default builds and configurations communicate with AEIV Global-operated endpoints (for example for realtime/call signalling), and these defaults should be reviewed against your intended deployment model.`,
        ],
      },
      {
        type: "group",
        heading: "AEIV-hosted installations",
        items: [
          `Data is processed within the hosting environment operated for BlissWork, and AEIV Global may perform operational and administrative processing necessary to provide, maintain, secure, and support the Service.`,
          `The actual hosting region, providers, and data flows depend on the deployment and are described in the applicable service documentation or customer agreement.`,
        ],
      },
    ],
  },
  {
    n: 7,
    title: "Third-party services and disclosures",
    body: [
      {
        type: "p",
        text: `Depending on the deployment configuration and features used, information may be sent to or processed by categories of services that can include:`,
      },
      {
        type: "ul",
        items: [
          `BlissWork's realtime and call-signalling infrastructure`,
          `Email/SMTP services, which may receive recipient addresses, email content, account/security links, notifications, and attachments`,
          `Google services (OAuth/Gmail APIs and, if enabled, geolocation functionality) and Microsoft identity/Graph services, including Teams messaging where enabled`,
          `Slack, when you or your organisation enables Slack messaging`,
          `Map and geolocation providers for map-related requests, which may include coordinates or an approximate location derived from public IP address`,
          `A payment service provider, which processes payment, transaction, contact, device/network, and fraud-prevention information under its own privacy terms`,
          `S3-compatible object storage when selected for attachments, generated media, or recordings`,
          `A configured encryption-key-management service, offsite backup destination, and operational alert receiver`,
          `Public certificate authorities, where automatic public TLS certificate issuance is enabled`,
          `A currency-exchange-rate data provider, used to refresh billing rate calculations`,
          `App-distribution platforms (such as the Microsoft Store), which may process information under their own terms when you obtain or update the Service through them`,
        ],
      },
      {
        type: "p",
        text: `Users may also choose to open or share information through external services such as maps or messaging apps; those services receive information included in the link or share action and may collect their own network metadata.`,
      },
      {
        type: "p",
        text: `Some of these services are optional, customer-selected, or used only for a specific feature; the provider, destination, and data transferred depend on the actual configuration. AEIV Global maintains an accurate provider/subprocessor list, available on request, and distinguishes providers selected by AEIV Global from those configured independently by customers.`,
      },
      {
        type: "p",
        text: `We do not sell or rent your personal information to data brokers, advertisers, or any third party for their own marketing. We disclose personal information to law enforcement or other authorities only when compelled by valid legal process, or where strictly necessary to protect the rights, safety, and security of our users, the public, or AEIV Global, and, where legally permitted, we will notify the affected organisation before disclosing.`,
      },
    ],
  },
  {
    n: 8,
    title: "International data transfers",
    body: [
      {
        type: "p",
        text: `Depending on the hosting model, service configuration, connected integrations, and the location of users, information may be processed in India or other countries. Transfers can occur through the hosting environment, external integrations, email delivery, storage, backups, support access, or other configured services.`,
      },
      {
        type: "p",
        text: `Where cross-border transfer safeguards are required by applicable law, we apply the mechanisms recognised for your jurisdiction, such as Standard Contractual Clauses (SCCs) approved by the European Commission, the UK International Data Transfer Agreement/Addendum, or reliance on applicable adequacy decisions. You may contact us to request more information about the safeguards applicable to your deployment. Organisations operating their own installations should review the destinations and providers they configure and their own obligations for cross-border processing.`,
      },
    ],
  },
  {
    n: 9,
    title: "Data retention and deletion",
    body: [
      {
        type: "p",
        text: `We retain information for as long as needed for the purpose for which it was collected, subject to applicable legal, security, contractual, and operational requirements. Specific periods depend on the data category and deployment. The Mail feature includes a Deleted folder and Restore action; please check your organisation's current deployment for the applicable retention window for that feature.`,
      },
      {
        type: "p",
        text: `When an account is deleted, some information may remain where necessary for legitimate and lawful purposes, including shared messages, files, or records that other participants or the organisation continue to need; organisational audit and security records; billing and transaction records required for legal, accounting, or dispute purposes; and records needed to investigate security incidents or enforce agreements. Retention is limited to the relevant purpose, access is restricted, and information is deleted or anonymised when no longer needed, subject to applicable law and technical constraints.`,
      },
      {
        type: "group",
        heading: "How to delete your data",
        items: [
          `Delete your account: you may delete your individual account at any time from your account settings, or by contacting us.`,
          `Delete a workspace/organisation: an organisation administrator may delete the entire organisation, which is designed to render its data permanently unreadable through destruction of the organisation's encryption keys.`,
          `Timing: deletions take effect on active systems promptly; residual copies in encrypted backups are removed as those backups expire on the routine rotation cycle. We retain limited records only where required by law (for example, tax or accounting records).`,
        ],
      },
      {
        type: "p",
        text: `For customer-hosted installations, your organisation may control its own infrastructure, backups, and some retention settings; the customer agreement specifies the respective responsibilities of your organisation and AEIV Global.`,
      },
    ],
  },
  {
    n: 10,
    title: "Data export and your privacy rights",
    body: [
      {
        type: "p",
        text: `BlissWork includes reporting and export controls in some areas; availability depends on the module, selected date range, workspace/member scope, permissions, and deployment configuration. The existence of an export function does not by itself mean every category of your personal data is included in every export. Exported reports may contain sensitive organisational or member information and should be shared only with authorised recipients through approved channels.`,
      },
      {
        type: "p",
        text: `Subject to applicable law, you may have rights to request access to personal data, correction, deletion, portability or a copy, withdrawal of consent where processing is based on consent, objection or restriction where applicable, and grievance or complaint handling. Rights vary by jurisdiction and may be subject to lawful exceptions, including protection of other people's information, security, legal retention duties, and organisational recordkeeping requirements.`,
      },
      {
        type: "node",
        node: (
          <p className="text-[15px] leading-relaxed text-muted">
            To make a privacy request, contact us at <MailLink />. We may need to verify your identity
            and clarify the request. For workspace content in a customer-hosted or customer-managed
            environment, we may need to involve the relevant organisation. We will respond within the
            period required by applicable law, and we will not discriminate against you for exercising
            your rights.
          </p>
        ),
      },
    ],
  },
  {
    n: 11,
    title: "Security",
    body: [
      { type: "p", text: `We use or support technical and organisational measures intended to protect information, which may include:` },
      {
        type: "ul",
        items: [
          `Authentication and access controls, with CAPTCHA challenges and multi-factor authentication where configured or required`,
          `Tenant separation and permission checks between organisations`,
          `Encryption in transit (TLS) and encryption of selected stored data at rest`,
          `Password hashing (passwords are never stored in plaintext)`,
          `Audit and operational logs, maintained in a tamper-evident form for security and accountability`,
          `Backup and recovery processes, and monitoring/incident-response procedures`,
        ],
      },
      {
        type: "p",
        text: `We advise users never to disclose passwords, MFA codes, backup codes, reset links, session cookies, or access tokens, and never to include secrets or private customer/message data in support requests. The exact controls depend on the deployed version and configuration; no system can be guaranteed to be completely secure.`,
      },
      {
        type: "node",
        node: (
          <p className="text-[15px] leading-relaxed text-muted">
            Reporting a vulnerability: we welcome responsible disclosure. If you believe you have found
            a security issue, please email <MailLink />. We will acknowledge your report and work with
            you to resolve it, and we ask that you give us a reasonable opportunity to fix the issue
            before disclosing it publicly.
          </p>
        ),
      },
    ],
  },
  {
    n: 12,
    title: "Security incidents",
    body: [
      {
        type: "p",
        text: `AEIV Global is responsible for coordinating the product-level response to security incidents involving BlissWork. For customer-hosted installations, the customer must cooperate by providing relevant information and access when necessary to investigate an incident affecting that installation.`,
      },
      {
        type: "p",
        text: `If we become aware of a security incident that compromises your personal information, we will notify the affected organisations and users, and the relevant supervisory authorities, without undue delay and as required by applicable law (including the GDPR and India's DPDP Act, 2023) and the applicable customer agreement.`,
      },
    ],
  },
  {
    n: 13,
    title: "Children and users under 18",
    body: [
      {
        type: "p",
        text: `BlissWork is primarily a workplace collaboration product. Our current product intention is that people of any age may use the Service, with users recommended to be over 13; this recommendation is not itself an age-verification mechanism or an adults-only restriction.`,
      },
      {
        type: "p",
        text: `The handling of personal data belonging to users under 18 — particularly continuous Windows activity monitoring described in Section 5 — is under legal review. Disclosure in our terms, a user's download decision, or parental consent should not be assumed to authorise every form of monitoring. We are obtaining advice on the applicable child-data rules, monitoring restrictions, exemptions, age assurance, and any required consent or safeguards, and will update this section once that review is complete.`,
      },
      {
        type: "p",
        text: `Users can report inappropriate content through the reporting provisions available in the Service, where implemented. If you believe a child has provided us data in a manner inconsistent with this Policy, contact us and we will address it.`,
      },
    ],
  },
  {
    n: 14,
    title: "Region-specific disclosures",
    body: [
      {
        type: "p",
        text: `Privacy rights and obligations vary by jurisdiction. Depending on where you live and how the Service is provided, applicable laws may grant rights to access, correct, delete, obtain a copy of, or object to certain processing of personal data, and to complain to a regulator or seek grievance redressal. This section is a general summary, not a guarantee that every right is available in every jurisdiction.`,
      },
      {
        type: "sub",
        heading: "India (Digital Personal Data Protection Act, 2023)",
        text: `The DPDP Act and its implementing rules may apply to relevant processing. You may have rights to access, correct, and erase your data, to grievance redressal, and to nominate another individual to exercise your rights in the event of death or incapacity. The applicable roles, rights, notices, child-data obligations, and grievance process, including the appointment and contact details of a Grievance Officer, are being finalised with legal counsel and will be published here once confirmed; in the meantime, address any grievance using the contact details in Section 15.`,
      },
      {
        type: "sub",
        heading: "European Economic Area & United Kingdom (GDPR / UK GDPR)",
        text: `Where GDPR or UK GDPR applies, you have rights as described in Section 10 and may lodge a complaint with your local supervisory authority. Our legal bases are described in Section 3; cross-border transfer mechanisms are described in Section 8.`,
      },
      {
        type: "sub",
        heading: "United States and other jurisdictions",
        text: `Additional privacy laws (for example in California and other US states) may provide rights relating to access, deletion, correction, opt-out, or other processing. We do not sell or share personal information as those terms are defined under applicable state law, and we do not use it for cross-context behavioural advertising. The precise disclosures and obligations depend on the relevant law and the Service's activities in your jurisdiction.`,
      },
      {
        type: "sub",
        heading: "Other regions",
        text: `Residents of other countries (including under PIPEDA, LGPD, and comparable laws) may have equivalent rights over their personal information, which we honour to the extent required by local law. If your country grants you privacy rights not listed above, contact us and we will honour them as required by applicable law.`,
      },
    ],
  },
  {
    n: 15,
    title: "Contact us",
    body: [
      {
        type: "node",
        node: (
          <div className="space-y-5 text-[15px] leading-relaxed text-muted">
            <div>
              <p className="font-semibold text-fg">AEIV Global Private Limited</p>
              <p>Registered office: 24 B Layout, Bezonbagh, Nagpur, Maharashtra, India, 440014</p>
              <p>
                General &amp; privacy enquiries: <MailLink />
              </p>
              <p>
                Security &amp; vulnerability reports: <MailLink />
              </p>
            </div>
            <p className="text-sm text-muted/80">
              The names and contact details of any legally required Grievance Officer or privacy
              representative, and any dedicated in-product support channel, will be published here once
              confirmed.
            </p>
          </div>
        ),
      },
    ],
  },
  {
    n: 16,
    title: "Changes to this Policy",
    body: [
      {
        type: "p",
        text: `We may update this Policy to reflect changes to BlissWork, our data practices, or applicable law. We will revise the “Last updated” date above and, for material changes, provide notice where required by law or the applicable customer agreement. Continued use of the Service after an update does not, by itself, substitute for any consent or notice required by applicable law.`,
      },
    ],
  },
];

export default function Privacy() {
  const { open } = useDownload();
  return (
    <>
      <PageHero
        eyebrow="Legal"
        title={
          <>
            Privacy <span className="text-gradient">Policy</span>
          </>
        }
        lead="How AEIV Global Private Limited collects, uses, and protects your information across BlissWork — written plainly, and applied the same way for every user, in every country."
      />

      <Section>
        <Container className="max-w-3xl">
          <Reveal>
            <p className="text-sm text-muted">
              Version 1.1 · Last updated: <span className="font-medium text-fg">{LAST_UPDATED}</span> ·
              Applies to BlissWork worldwide
            </p>
          </Reveal>
          <Reveal delay={0.05}>
            <div className="mt-6">
              <LegalIntro paragraphs={INTRO} />
            </div>
          </Reveal>
          <div className="mt-5">
            <LegalSections sections={SECTIONS} />
          </div>
        </Container>
      </Section>

      <Section className="pb-28 pt-0">
        <Container className="text-center">
          <Reveal>
            <h2 className="mx-auto max-w-xl text-balance text-3xl font-semibold tracking-tight text-fg sm:text-4xl">
              A workspace your team can trust
            </h2>
            <p className="mx-auto mt-4 max-w-lg text-base text-muted">
              Private by design, encrypted by default. Bring BlissWork to your team and feel the
              difference.
            </p>
            <div className="mt-7 flex flex-wrap items-center justify-center gap-3">
              <Button size="xl" onClick={open}>
                <Download size={17} />
                Get the App
              </Button>
              <Link to="/about" className={button({ size: "xl", variant: "secondary" })}>
                About BlissWork
                <ArrowRight size={16} />
              </Link>
            </div>
          </Reveal>
        </Container>
      </Section>
    </>
  );
}
