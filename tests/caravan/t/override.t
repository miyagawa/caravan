# caravan: overriding a dependency anywhere in the tree (PER-74): Test::Fatal requires
# Try::Tiny, and the cpanfile's range, dist or url for Try::Tiny decides which one it gets
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::LibDir;


my $app = cli();
my $dir = $app->dir;
my $version = sub {
    $app->run_ok("exec", "perl", "-MTest::Fatal", "-e", 'print $Try::Tiny::VERSION, ($Try::Tiny::PATCHED ? " patched" : "")');
    $app->stdout;
};

# a range applies wherever the module is required
$app->write_cpanfile("requires 'Test::Fatal';\nrequires 'Try::Tiny', '== 0.30';\n");
$app->run_ok("install");
is $version->(), "0.30", "Test::Fatal gets the cpanfile's Try::Tiny";
like $dir->child('cpanfile.snapshot')->slurp, qr/^  Try-Tiny-0\.30$/m;

# dist pins the release, with no version needed
$app->write_cpanfile("requires 'Test::Fatal';\nrequires 'Try::Tiny', dist => 'ETHER/Try-Tiny-0.29.tar.gz';\n");
$app->run_ok("install");
is $version->(), "0.29", "dist => picks the release";
like $dir->child('cpanfile.snapshot.sha256')->slurp, qr{^[0-9a-f]{64}  E/ET/ETHER/Try-Tiny-0\.29\.tar\.gz$}m, "and its digest is recorded";
like $dir->child('cpanfile.snapshot')->slurp, qr{^  Try-Tiny-0\.29\n    pathname: E/ET/ETHER/Try-Tiny-0\.29\.tar\.gz$}m, "and the snapshot pins it by its PAUSE path";

# a version and a dist (from Carton's xt/cli/dist.t)
my $pinned = cli();
$pinned->write_cpanfile("requires 'Try::Tiny', '0.29',\n  dist => 'ETHER/Try-Tiny-0.29.tar.gz';\n");
$pinned->run_ok("install");
$pinned->run_ok("list");
like $pinned->stdout, qr/^Try::Tiny \(0\.29\)$/m, "a version and dist =>: list has 0.29";
$pinned->run_ok("exec", "perl", "-MTry::Tiny", "-e", 'print $Try::Tiny::VERSION');
is $pinned->stdout, "0.29", "... exec loads it";
like $pinned->dir->child('cpanfile.snapshot')->slurp, qr{^    pathname: E/ET/ETHER/Try-Tiny-0\.29\.tar\.gz$}m, "... the snapshot has ETHER's release";

# == and a dist (from Carmel's t/dist.t)
my $exact = cli();
$exact->write_cpanfile("requires 'Try::Tiny', '== 0.29',\n  dist => 'ETHER/Try-Tiny-0.29.tar.gz';\n");
$exact->run_ok("install");
$exact->run_ok("list");
like $exact->stdout, qr/^Try::Tiny \(0\.29\)$/m, "== and dist =>: list has 0.29";
like $exact->dir->child('cpanfile.snapshot')->slurp, qr{^  Try-Tiny-0\.29\n    pathname: E/ET/ETHER/Try-Tiny-0\.29\.tar\.gz$}m, "... pinned to ETHER's release";
$exact->run_ok("exec", "perl", "-MTry::Tiny", "-e", 'print $Try::Tiny::VERSION');
is $exact->stdout, "0.29", "... exec loads it";

# a patched tarball committed with the project
my $build = $dir->child('build/Try-Tiny-0.32');
$build->child('lib/Try')->mkpath;
$build->child('Makefile.PL')->spew(qq{use ExtUtils::MakeMaker; WriteMakefile(NAME => "Try::Tiny", VERSION_FROM => "lib/Try/Tiny.pm");\n});
$build->child('lib/Try/Tiny.pm')->spew(qq{package Try::Tiny;\nour \$VERSION = "0.32";\nour \$PATCHED = 1;\nuse Exporter 'import';\nour \@EXPORT = qw(try catch finally);\nsub try(&;\@) { my \$c = shift; my \@r = eval { \$c->() }; \@r }\nsub catch(&;\@) { \@_ }\nsub finally(&;\@) { \@_ }\n1;\n});
$build->child('META.json')->spew(qq({"name":"Try-Tiny","version":"0.32","meta-spec":{"version":2}}\n));
$dir->child('patches')->mkpath;
system("tar", "-C", $dir->child('build'), "-czf", $dir->child('patches/Try-Tiny-0.32-patched.tar.gz'), "Try-Tiny-0.32") == 0 or die;

$app->write_cpanfile("requires 'Test::Fatal';\nrequires 'Try::Tiny', url => 'patches/Try-Tiny-0.32-patched.tar.gz';\n");
$app->run_ok("install");
is $version->(), "0.32 patched", "Test::Fatal gets the patched Try::Tiny";
my $snap = $dir->child('cpanfile.snapshot')->slurp;
like $snap, qr/^  Try-Tiny-0\.32-patched\n    pathname: \n/m, "the snapshot names it after the tarball, with no PAUSE path";
unlike $dir->child('cpanfile.snapshot.sha256')->slurp, qr/Try-Tiny/, "and no digest: the tarball is in the project";

# a second project wanting CPAN's Try::Tiny 0.32 doesn't get the patched build
my $other = cli();
$other->write_cpanfile("requires 'Try::Tiny', '== 0.32';\n");
$other->run_ok("install");
$other->run_ok("exec", "perl", "-MTry::Tiny", "-e", 'print $Try::Tiny::PATCHED ? "patched" : "cpan"');
is $other->stdout, "cpan";

# caravan lib install: a target's range is the version its requirers get too (cpm's Fixed
# resolver, from 21_resolver_option.t)
my $lib = $dir->child('lib');
$app->run_ok("lib", "install", "-L", "lib", "Try::Tiny==0.30", "Test::Fatal");
is installed_version($lib, "Try-Tiny"), "0.30", "lib install: Test::Fatal's Try::Tiny is the target's version";
ok installed_version($lib, "Test-Fatal"), "and Test::Fatal is installed";

done_testing;
