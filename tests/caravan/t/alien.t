# caravan: an XS module linked against an Alien's shared library keeps working when its
# rollout moves away from the artifact repository (Carmel #61): the library path is rewritten to
# @loader_path (macOS) or $ORIGIN (Linux's RUNPATH) and the library is rolled out with it,
# though HTML::T5 needs Alien::TidyHTML5 only at configure time.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';

plan skip_all => "macOS and Linux only" unless $^O eq 'darwin' || $^O eq 'linux';
plan skip_all => "needs readelf" if $^O eq 'linux' && !grep { -x "$_/readelf" } split /:/, $ENV{PATH};
plan skip_all => "needs cmake to build tidy-html5" unless grep { -x "$_/cmake" } split /:/, $ENV{PATH};

my $app = cli();
$app->write_cpanfile("requires 'HTML::T5';\n");
$app->run_ok("install");
# some toolchains link the bundle with no LC_RPATH at all, so it can't find @rpath/libtidy
# even in the artifact repository (seen on GitHub's macOS runners): nothing for a rollout to rewrite
$app->run("exec", "perl", "-MHTML::T5", "-e", "print q{ok}");
if ($app->exit_code != 0 && $app->stderr =~ /libtidy/ && $app->stderr =~ /Library not loaded|image not found|cannot open shared object file/) {
    diag $app->stderr;
    pass "skipped: HTML::T5 doesn't load from the artifact repository here either";
    done_testing;
    exit;
}
is $app->exit_code, 0, "caravan exec loads HTML::T5 from the artifact repository" or diag $app->stderr;
is $app->stdout, "ok";
$app->run_ok("install", "--local");

my $name = $^O eq 'darwin' ? 'T5.bundle' : 'T5.so';
my ($bundle) = grep /\Q$name\E$/, map { chomp; $_ } `find @{[ $app->dir ]}/local -name $name`;
ok $bundle, "rolled out $name";
if ($^O eq 'darwin') {
    my $cmds = `otool -l $bundle`;
    like $cmds, qr{path \@loader_path/}, "rpath is relative";
    unlike $cmds, qr{path .*/builds/}, "no rpath into the artifact repository";
} else {
    my $dyn = `readelf -d $bundle`;
    diag grep { /PATH/ } split /^/m, $dyn;
    unlike $dyn, qr{R(?:UN)?PATH.*/builds/}, "no RUNPATH into the artifact repository";
}

my $elsewhere = Path::Tiny->tempdir;
system("cp", "-R", $app->dir->child('local')->stringify, "$elsewhere/") == 0 or die;
my $out = `$^X -I$elsewhere/local/lib/perl5 -MHTML::T5 -e 'print "ok"' 2>&1`;
is $out, "ok", "loads from a copy of local/";

done_testing;
