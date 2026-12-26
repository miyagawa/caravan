# bead: a library whose path has a ':' can't go on PERL5LIB, which perl splits at ':', so
# -l / -L naming one is refused before anything is built, with a message saying why
# (cpanminus #498). Before, the build steps saw two wrong directories, and the tests of a
# dist whose dependencies were installed failed to find them.
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'carmel';

my $bead = Bead::Test::bead_bin();
my $app = cli(clean => 1);
$app->dir->child("Colon-Dist-0.01/lib/Colon")->mkpath;
$app->write_file("Colon-Dist-0.01/lib/Colon/Dist.pm", "package Colon::Dist;\nour \$VERSION = '0.01';\n1;\n");
$app->write_file("Colon-Dist-0.01/Makefile.PL", "use ExtUtils::MakeMaker;\nWriteMakefile(NAME => 'Colon::Dist', VERSION => '0.01');\n");
$app->dir->child("a:b")->mkpath;

for my $cmd (["cpanm", "-L"], ["cpanm", "-l"], ["cpm", "install", "-L"], ["lib", "install", "-l"]) {
    $app->cmd($bead, @$cmd, "a:b/lib", "./Colon-Dist-0.01");
    isnt $app->exit_code, 0, "@$cmd a:b/lib: refused";
    like $app->stderr . $app->stdout, qr{a:b/lib: the library can't have a ':' in its path, which PERL5LIB would split it at}, "@$cmd: says why";
    ok !-e $app->dir->child("a:b/lib"), "@$cmd: nothing installed";
}

$app->cmd($bead, "cpanm", "-L", "ab", "./Colon-Dist-0.01");
is $app->exit_code, 0, "a path without one installs" or diag $app->stderr;

done_testing;
