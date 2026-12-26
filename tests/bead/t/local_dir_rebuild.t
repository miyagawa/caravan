# bead: a dist in a directory (`url => 'file:vendor/Foo'`) is built again once a file in the
# directory changes. Its build was found by its name and version alone, so an edit that
# kept the version was never installed (PER-150). A rolled-out lib gets the new build too,
# though it's at the same path in the artifact repository.
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'carmel';

my $bead = Bead::Test::bead_bin();
my $app = cli(clean => 1);
my $d = $app->dir->child('vendor/Ld');
$d->child('lib/Bead/Test')->mkpath;
$d->child('Makefile.PL')->spew(qq{use ExtUtils::MakeMaker; WriteMakefile(NAME => "Bead::Test::Ld", VERSION_FROM => "lib/Bead/Test/Ld.pm");\n});
my $pm = $d->child('lib/Bead/Test/Ld.pm');
my $t = time;
my $write = sub {
    my ($version, $says) = @_;
    $pm->spew(qq{package Bead::Test::Ld;\nour \$VERSION = "$version";\nsub says { "$says" }\n1;\n});
    # each edit a while after the last, whatever the filesystem's clock keeps
    $t += 2;
    utime $t, $t, "$pm" or die $!;
};
my $says = sub {
    $app->cmd($bead, "exec", "perl", "-MBead::Test::Ld", "-e", 'print Bead::Test::Ld->says, " ", $INC{"Bead/Test/Ld.pm"}');
    $app->stdout;
};

$write->("0.01", "one");
$app->write_cpanfile("requires 'Bead::Test::Ld', url => 'file:vendor/Ld';\n");
$app->cmd_ok($bead, "install");
like $says->(), qr/^one /;

$app->cmd_ok($bead, "install");
like $app->stdout . $app->stderr, qr/all reused|Nothing to install|up to date/i, "an unchanged directory isn't built again" or diag $app->stdout, $app->stderr;

$write->("0.01", "two");
$app->cmd_ok($bead, "install");
like $says->(), qr/^two /, "an edit is built, at the same version";

# rolled out: the lib follows a rebuild at the same path
$app->cmd_ok($bead, "install", "-L", "local");
like $says->(), qr{^two .*/local/lib/perl5/}, "exec loads the rolled-out lib";
$write->("0.01", "three");
$app->cmd_ok($bead, "install");
like $says->(), qr{^three .*/local/lib/perl5/}, "which a rebuild at the same path refreshes";

# a second destination leaves local/ as it was: exec doesn't load what's stale there
$write->("0.02", "four");
$app->cmd_ok($bead, "install", "-L", "deploy");
like $app->dir->child('deploy/lib/perl5/Bead/Test/Ld.pm')->slurp, qr/four/, "install -L to a second directory";
like $says->(), qr{^four }, "exec loads the new build, not the lib left behind";
$app->cmd_ok($bead, "install");
like $says->(), qr{^four .*/local/lib/perl5/}, "and local/ again once an install has brought it up to date";
like $app->dir->child('cpanfile.snapshot')->slurp, qr/Bead::Test::Ld 0\.02/;

done_testing;
