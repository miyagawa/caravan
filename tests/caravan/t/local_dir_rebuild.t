# caravan: a dist in a directory (`url => 'file:vendor/Foo'`) is built again once a file in the
# directory changes. Its build was found by its name and version alone, so an edit that
# kept the version was never installed (PER-150). A rolled-out lib gets the new build too,
# though it's at the same path in the artifact repository.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';

my $app = cli(clean => 1);
my $d = $app->dir->child('vendor/Ld');
$d->child('lib/Caravan/Test')->mkpath;
$d->child('Makefile.PL')->spew(qq{use ExtUtils::MakeMaker; WriteMakefile(NAME => "Caravan::Test::Ld", VERSION_FROM => "lib/Caravan/Test/Ld.pm");\n});
my $pm = $d->child('lib/Caravan/Test/Ld.pm');
my $t = time;
my $write = sub {
    my ($version, $says) = @_;
    $pm->spew(qq{package Caravan::Test::Ld;\nour \$VERSION = "$version";\nsub says { "$says" }\n1;\n});
    # each edit a while after the last, whatever the filesystem's clock keeps
    $t += 2;
    utime $t, $t, "$pm" or die $!;
};
my $says = sub {
    $app->run("exec", "perl", "-MCaravan::Test::Ld", "-e", 'print Caravan::Test::Ld->says, " ", $INC{"Caravan/Test/Ld.pm"}');
    $app->stdout;
};

$write->("0.01", "one");
$app->write_cpanfile("requires 'Caravan::Test::Ld', url => 'file:vendor/Ld';\n");
$app->run_ok("install");
like $says->(), qr/^one /;

$app->run_ok("install");
like $app->stdout . $app->stderr, qr/all reused|Nothing to install|up to date/i, "an unchanged directory isn't built again" or diag $app->stdout, $app->stderr;

$write->("0.01", "two");
$app->run_ok("install");
like $says->(), qr/^two /, "an edit is built, at the same version";

# rolled out: the lib follows a rebuild at the same path
$app->run_ok("install", "--local");
like $says->(), qr{^two .*/local/lib/perl5/}, "exec loads the rolled-out lib";
$write->("0.01", "three");
$app->run_ok("install");
like $says->(), qr{^three .*/local/lib/perl5/}, "which a rebuild at the same path refreshes";

$write->("0.02", "four");
$app->run_ok("install");
like $says->(), qr{^four .*/local/lib/perl5/}, "and a new version";
like $app->dir->child('cpanfile.snapshot')->slurp, qr/Caravan::Test::Ld 0\.02/;

done_testing;
