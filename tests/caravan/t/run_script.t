# caravan: `caravan run` gives a script its own environment, as `uv run` does with inline
# metadata (PER-72): a =for cpanfile or =begin cpanfile block (and --with), or --with outside a project, installs into the artifact repository once and runs
# with exactly those modules, in a project or not; a project's own modules aren't in it.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::Web;
use File::Basename ();

my $caravan = Caravan::Test::caravan_bin();

# a stand-in for public CPAN (Caravan::Test::Web), so the latest Try::Tiny stays 0.32 when CPAN
# has a newer one
my $web = Caravan::Test::Web->new;
$web->release('Try-Tiny', $_) for '0.30', '0.31', '0.32';
$web->release('Class-Tiny', '1.008');
$web->public_index;
local $ENV{CARAVAN_TEST_WEB} = $web->dir;

my $block = sub { "=begin cpanfile\n\n$_[0]\n=end cpanfile\n\n=cut\n\n" };
my $probe = 'print eval { require Try::Tiny; 1 } ? "Try::Tiny $Try::Tiny::VERSION\n" : "no Try::Tiny\n"; '
  . 'print eval { require Class::Tiny; 1 } ? "Class::Tiny\n" : "no Class::Tiny\n"; print "args=@ARGV\n";';

# outside a project
my $app = cli(clean => 1);
$app->write_file("app.pl", $block->("requires 'Try::Tiny', '0.30';\n") . "$probe\n");
$app->run("run", "app.pl", "a", "b");
is $app->exit_code, 0 or diag $app->stderr;
is $app->stdout, "Try::Tiny 0.32\nno Class::Tiny\nargs=a b\n", "the block's modules, and only those; stdout is the script's";
like $app->stderr, qr/Try-Tiny/, "the install reports on stderr";
ok !$app->dir->child("cpanfile")->exists && !$app->dir->child(".caravan")->exists, "nothing written next to the script";

$app->run("run", "app.pl");
is $app->stdout, "Try::Tiny 0.32\nno Class::Tiny\nargs=\n", "a second run";
is $app->stderr, "", "a second run uses the cached environment";

$app->run("run", "--refresh", "app.pl");
is $app->stdout, "Try::Tiny 0.32\nno Class::Tiny\nargs=\n";
like $app->stderr, qr/^Installed \d+ dists? in /m, "--refresh resolves again";

$app->run("run", "--with", "Class::Tiny", "app.pl");
is $app->stdout, "Try::Tiny 0.32\nClass::Tiny\nargs=\n", "--with adds to the block";

# =for cpanfile, compact: one line, or a paragraph
$app->write_file("one.pl", "=for cpanfile Try::Tiny>=0.30 Class::Tiny\n\n=cut\n\n$probe\n");
$app->run("run", "one.pl");
is $app->exit_code, 0 or diag $app->stderr;
is $app->stdout, "Try::Tiny 0.32\nClass::Tiny\nargs=\n", "=for cpanfile on one line";
$app->write_file("para.pl", "=for cpanfile\nTry::Tiny >= 0.30, < 1\n\n=cut\n\n$probe\n");
$app->run("run", "para.pl");
is $app->stdout, "Try::Tiny 0.32\nno Class::Tiny\nargs=\n", "=for cpanfile as a paragraph, a range with spaces";
$app->write_file("cut.pl", "#!/usr/bin/env perl\n=for cpanfile\nTry::Tiny>=0.30\n=cut\n$probe\n");
$app->run("run", "cut.pl");
is $app->exit_code, 0 or diag $app->stderr;
is $app->stdout, "Try::Tiny 0.32\nno Class::Tiny\nargs=\n", "=for cpanfile right after the #! line, =cut with no blank line before it";
$app->write_file("comment.pl", "=for cpanfile\nTry::Tiny >= 0.30 # the probe needs it\n=cut\n$probe\n");
$app->run("run", "comment.pl");
is $app->exit_code, 0 or diag $app->stderr;
is $app->stdout, "Try::Tiny 0.32\nno Class::Tiny\nargs=\n", "a compact spec with a # comment after it";

$app->write_file("plain.pl", "$probe\n");
$app->run("run", "plain.pl");
is $app->exit_code, 0 or diag $app->stderr;
like $app->stdout, qr/^no Try::Tiny$/m, "outside a project, a script without a block gets core modules only";

$app->run("run", "--with", "Try::Tiny==0.31", "-e", 'print "$Try::Tiny::VERSION\n" if require Try::Tiny');
is $app->stdout, "0.31\n", "--with a version range, with -e";

$app->write_file("exit.pl", $block->("") . "exit 3;\n");
$app->run("run", "exit.pl");
is $app->exit_code, 3, "the script's exit code";

# the shebang form: perl would hand a #! that isn't perl's back to it, so caravan loads the script itself
my $bin = Path::Tiny->tempdir;
symlink $caravan, "$bin/caravan" or die $!;
$app->write_file("tool", "#!/usr/bin/env -S caravan run --script\n" . $block->("requires 'Try::Tiny';\n") . 'use FindBin; print "$0 $FindBin::Bin\n";' . "$probe\n");
chmod 0755, $app->dir->child("tool");
{
    local $ENV{PATH} = "$bin:$ENV{PATH}";
    $app->cmd("./tool", "x");
}
is $app->exit_code, 0 or diag $app->stderr;
like $app->stdout, qr{^\./tool \S+\nTry::Tiny 0\.32\nno Class::Tiny\nargs=x\n\z}, "#!/usr/bin/env -S caravan run --script";

# inside a project: a block wins over the project; a plain script is the project's (--with alone adds to the project: run_with_project.t)
my $proj = cli(clean => 1);
$proj->write_cpanfile("requires 'Class::Tiny';\n");
$proj->run_ok("install");
$proj->write_file("app.pl", $block->("requires 'Try::Tiny';\n") . "$probe\n");
$proj->run("run", "app.pl");
is $proj->stdout, "Try::Tiny 0.32\nno Class::Tiny\nargs=\n", "in a project, a script's block is its environment, without the project's modules";
$proj->write_file("plain.pl", "$probe\n");
$proj->run("run", "plain.pl");
is $proj->stdout, "no Try::Tiny\nClass::Tiny\nargs=\n", "a plain script runs with the project's modules";

done_testing;
