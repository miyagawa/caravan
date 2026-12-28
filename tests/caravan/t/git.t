# caravan: cpanfile `git => URL, ref => REF` builds that commit into the artifact repository.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';

plan skip_all => "no git" unless `git --version` =~ /git/;

my $app = cli();

# a dist in a git repo: v1 tagged, then a v2 commit
my $repo = $app->dir->child('Gt-Dist.git');
$repo->child('lib/Caravan/Test')->mkpath;
$repo->child('Makefile.PL')->spew(qq{use ExtUtils::MakeMaker; WriteMakefile(NAME => "Caravan::Test::Gt", VERSION_FROM => "lib/Caravan/Test/Gt.pm");\n});
my $pm = $repo->child('lib/Caravan/Test/Gt.pm');
$pm->spew(qq{package Caravan::Test::Gt;\nour \$VERSION = "1";\n1;\n});
my @git = ("git", "-C", "$repo", "-c", "user.name=t", "-c", "user.email=t\@t");
system(@git, "init", "-q") == 0 or die;
system(@git, "add", "-A") == 0 && system(@git, "commit", "-qm", "one") == 0 && system(@git, "tag", "v1") == 0 or die;
$pm->spew(qq{package Caravan::Test::Gt;\nour \$VERSION = "2";\n1;\n});
system(@git, "commit", "-qam", "two") == 0 or die;

$app->write_cpanfile(<<"EOF");
requires 'Caravan::Test::Gt', git => 'file://$repo', ref => 'v1';
EOF
$app->run_ok("install");
$app->run_ok("exec", "perl", "-MCaravan::Test::Gt", "-e", 'print $Caravan::Test::Gt::VERSION');
is $app->stdout, "1", "the ref's version";
like $app->dir->child('cpanfile.snapshot')->slurp, qr/Caravan::Test::Gt 1/;

# again: the commit is built already (cpm builds a Git source on every run; caravan doesn't)
$app->run_ok("install");
like $app->stderr, qr/^Up to date \(1 dist\)$/m, "a second install builds nothing" or diag $app->stderr;

done_testing;
