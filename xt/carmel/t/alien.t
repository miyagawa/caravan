# bead: an XS module linked against an Alien's shared library keeps working when its
# rollout moves away from the store (Carmel #61): the library path is rewritten to
# @loader_path and the library is rolled out with it, though HTML::T5 needs
# Alien::TidyHTML5 only at configure time.
use strict;
use Test::More;
use Bead::XT;
use Bead::XT::CLI 'carmel';

plan skip_all => "bead only" unless Bead::XT::is_bead();
plan skip_all => "macOS only (\@loader_path)" unless $^O eq 'darwin';
plan skip_all => "needs cmake to build tidy-html5" unless grep { -x "$_/cmake" } split /:/, $ENV{PATH};

my $app = cli();
$app->write_cpanfile("requires 'HTML::T5';\n");
$app->run_ok("install");
# some toolchains link the bundle with no LC_RPATH at all, so it can't find @rpath/libtidy
# even in the store (seen on GitHub's macOS runners): nothing for a rollout to rewrite
$app->run("exec", "perl", "-MHTML::T5", "-e", "print q{ok}");
if ($app->stdout ne "ok") {
    diag $app->stderr;
    pass "skipped: HTML::T5 doesn't load from the store here either";
    done_testing;
    exit;
}
$app->run_ok("rollout");

my ($bundle) = grep /T5\.bundle$/, map { chomp; $_ } `find @{[ $app->dir ]}/local -name T5.bundle`;
ok $bundle, "rolled out T5.bundle";
my $cmds = `otool -l $bundle`;
like $cmds, qr{path \@loader_path/}, "rpath is relative";
unlike $cmds, qr{path .*/builds/}, "no rpath into the store";

my $elsewhere = Path::Tiny->tempdir;
system("cp", "-R", $app->dir->child('local')->stringify, "$elsewhere/") == 0 or die;
my $out = `$^X -I$elsewhere/local/lib/perl5 -MHTML::T5 -e 'print "ok"' 2>&1`;
is $out, "ok", "loads from a copy of local/";

done_testing;
