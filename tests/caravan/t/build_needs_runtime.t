# caravan: builds into the artifact repository run make while their runtime requirements install (PER-53). A dist
# whose make loads a module it declares only as a runtime requirement builds again once
# they are done, instead of failing. (Digest::SHA3: an XS build, and not installed in a usual
# perl, whose site_perl make would otherwise find it in.)
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';

my $caravan = Caravan::Test::caravan_bin();

my $app = cli(clean => 1);
$app->dir->child("Late-Use-0.01/lib/Late")->mkpath;
$app->write_file("Late-Use-0.01/lib/Late/Use.pm", "package Late::Use;\nour \$VERSION = '0.01';\n1;\n");
$app->write_file("Late-Use-0.01/Makefile.PL", <<'PL');
use ExtUtils::MakeMaker;
WriteMakefile(NAME => 'Late::Use', VERSION => '0.01', PREREQ_PM => { 'Digest::SHA3' => 0 });
sub MY::postamble { "pure_all :: loads_sha3\n\nloads_sha3 :\n\t\$(FULLPERL) -MDigest::SHA3 -e 1\n" }
PL
$app->cmd($^X, "-e", q{alarm shift; exec @ARGV or die $!}, "300", $caravan, "cpm", "install", "-L", "lib", "./Late-Use-0.01");
is $app->exit_code, 0, "builds although make needs a runtime requirement" or diag $app->stderr;
$app->cmd_ok("perl", "-Ilib/lib/perl5", "-MLate::Use", "-MDigest::SHA3", "-e", "1");

# a build that fails with its runtime requirements there too fails the install: it's tried twice,
# not again and again. (An artifact repository of its own: Digest::SHA3 is still to install.)
$app = cli(clean => 1);
$app->dir->child("Late-Broken-0.01/lib/Late")->mkpath;
$app->write_file("Late-Broken-0.01/lib/Late/Broken.pm", "package Late::Broken;\nour \$VERSION = '0.01';\n1;\n");
$app->write_file("Late-Broken-0.01/Makefile.PL", <<'PL');
use ExtUtils::MakeMaker;
WriteMakefile(NAME => 'Late::Broken', VERSION => '0.01', PREREQ_PM => { 'Digest::SHA3' => 0 });
sub MY::postamble { "pure_all :: broken\n\nbroken :\n\t\$(FULLPERL) -e 'open my \$\$f, q{>>}, \$\$ENV{LATE_BROKEN_TRIES} or die; print \$\$f qq{tried\\n}; exit 1'\n" }
PL
{
    # a parallel make that fails is run again alone, which would count twice
    local $ENV{CARAVAN_DISABLE} = "make-j";
    my $tries = $app->dir->child("tries");
    local $ENV{LATE_BROKEN_TRIES} = "$tries";
    $app->cmd($^X, "-e", q{alarm shift; exec @ARGV or die $!}, "300", $caravan, "cpm", "install", "-w", "2", "-L", "lib2", "./Late-Broken-0.01");
    is $app->exit_code, 1, "a build that fails both times fails the install" or diag $app->stderr;
    is $tries->exists ? $tries->slurp : "", "tried\n" x 2, "make ran twice" or diag $app->stderr;
}

done_testing;
