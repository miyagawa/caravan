# cpm install's lookups, in cpm's order: --resolver's first, then the default ones unless
# --no-default-resolvers; a project's cpanfile.snapshot is one of the defaults, so it comes
# after --resolver's and isn't read with --mirror-only or --no-default-resolvers. Resolver
# names are matched without regard to case, `snapshot,MIRROR` names the mirror its dists
# come from, and the last --mirror is the mirror.
use v5.24;
use warnings;
use experimental qw(lexical_subs signatures);
use Test::More;
use Bead::Test::Cpm;
use Path::Tiny;
use IO::Compress::Gzip qw(gzip $GzipError);

# a mirror whose index lists one module, and not common::sense
my $base = Path::Tiny->tempdir;
$base->child("modules")->mkpath;
my $index = "File: 02packages.details.txt\nLine-Count: 1\n\nBead::Test::Elsewhere 1 L/LO/LOCAL/Bead-Test-Elsewhere-1.tar.gz\n";
gzip \$index => $base->child("modules/02packages.details.txt.gz")->stringify or die $GzipError;

my $cpanfile = Path::Tiny->tempfile;
$cpanfile->spew("requires 'common::sense';\n");
my $snapshot = Path::Tiny->tempfile;
$snapshot->spew(<<'___');
# carton snapshot format: version 1.0
DISTRIBUTIONS
  common-sense-3.74
    pathname: M/ML/MLEHMANN/common-sense-3.74.tar.gz
    provides:
      common::sense 3.74
    requirements:
      ExtUtils::MakeMaker 0
___
my @project = ("--cpanfile", "$cpanfile", "--snapshot", "$snapshot");

subtest 'the default lookups follow --resolver' => sub () {
    my $r = cpm_install "-v", "--resolver", "02packages,file://$base", "common::sense";
    is $r->exit, 0, "a module the resolver's index lacks is found on CPAN" or diag $r->err;
    ok $r->installed_like(qr/^common-sense-/);

    $r = cpm_install "--resolver", "02packages,file://$base", "--no-default-resolvers", "common::sense";
    isnt $r->exit, 0, "not with --no-default-resolvers";
};

subtest 'a project snapshot is a default lookup' => sub () {
    my $r = cpm_install @project;
    ok $r->installed_like(qr/^common-sense-3\.74$/), "alone, it gives the version" or diag $r->err;

    $r = cpm_install @project, "--resolver", "metadb";
    is $r->exit, 0;
    ok $r->installed_like(qr/^common-sense-/) && !$r->installed_like(qr/^common-sense-3\.74$/), "--resolver's answer comes first" or diag $r->err;

    $r = cpm_install @project, "--mirror-only";
    is $r->exit, 0;
    ok $r->installed_like(qr/^common-sense-/) && !$r->installed_like(qr/^common-sense-3\.74$/), "--mirror-only: the mirror's index alone" or diag $r->err;
    unlike $r->err, qr/Loading distributions from/, "the snapshot isn't loaded";

    $r = cpm_install @project, "--no-default-resolvers", "--resolver", "metacpan";
    is $r->exit, 0;
    ok !$r->installed_like(qr/^common-sense-3\.74$/), "--no-default-resolvers: not read" or diag $r->err;
};

subtest 'resolver names and snapshot,MIRROR' => sub () {
    my $r = cpm_install "--resolver", "Snapshot", "--snapshot", "$snapshot", "common::sense";
    ok $r->installed_like(qr/^common-sense-3\.74$/), "Snapshot" or diag $r->err;

    $r = cpm_install "--resolver", "MetaDB", "--no-default-resolvers", "common::sense";
    is $r->exit, 0, "MetaDB" or diag $r->err;

    $r = cpm_install "--resolver", "snapshot,https://cpan.metacpan.org/", "--mirror", "file://$base", "--snapshot", "$snapshot", "common::sense";
    ok $r->installed_like(qr/^common-sense-3\.74$/), "snapshot,MIRROR fetches from MIRROR, not --mirror" or diag $r->err;
};

subtest 'the last --mirror is the mirror' => sub () {
    my $r = cpm_install "--mirror", "https://cpan.metacpan.org/", "--mirror", "file://$base", "--mirror-only", "common::sense";
    isnt $r->exit, 0, "a module only the earlier mirror has isn't found";
};

done_testing;
