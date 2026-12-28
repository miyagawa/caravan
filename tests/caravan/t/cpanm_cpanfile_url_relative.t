# caravan: a cpanfile url can be a path relative to the cpanfile, whatever the cwd:
# file:patches/x.tar.gz (as URI::file reads it), a plain patches/x.tar.gz, or
# file://patches/x.tar.gz. From cpanminus's xt/cpanfile_url_relative.t.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::LibDir;
use Caravan::Test::Snapshot;

my $src = "$Caravan::Test::LibDir::TESTDIST/CPAN-Dummy-Test-PP";

for my $url ("file:patches/CPAN-Dummy-Test-PP-0.01.tar.gz", "patches/CPAN-Dummy-Test-PP-0.01.tar.gz", "file://patches/CPAN-Dummy-Test-PP-0.01.tar.gz") {
    subtest $url => sub {
        my $app = cli(own_home => 1);
        my $project = $app->dir->child("project")->realpath;
        $project->child("patches")->mkpath;
        $app->dir->child("build")->mkpath;
        system("cp", "-R", $src, $app->dir->child("build/CPAN-Dummy-Test-PP-0.01")) == 0 or die;
        system("tar", "-C", $app->dir->child("build"), "-czf", $project->child("patches/CPAN-Dummy-Test-PP-0.01.tar.gz"),
            map "CPAN-Dummy-Test-PP-0.01/$_", qw(Makefile.PL META.json lib)) == 0 or die;
        $project->child("cpanfile")->spew("requires 'CPAN::Dummy::Test::PP', url => '$url';\n");

        # from the directory above the project
        $app->run("install", "--cpanfile", "project/cpanfile");
        is $app->exit_code, 0 or diag $app->stderr;
        my ($dist) = Caravan::Test::Snapshot->load($project->child("cpanfile.snapshot"))->distributions;
        is $dist && $dist->name, "CPAN-Dummy-Test-PP-0.01", "the snapshot has the release";
        is $dist && $dist->version_for("CPAN::Dummy::Test::PP"), "0.01";
        like $app->build_log, qr!^Fetching \Qfile://$project/patches/CPAN-Dummy-Test-PP-0.01.tar.gz\E$!m, "relative to the cpanfile";
        $app->run_in_dir("project", "exec", "perl", "-MCPAN::Dummy::Test::PP", "-e", 'print $CPAN::Dummy::Test::PP::VERSION');
        is $app->stdout, "0.01", "installed" or diag $app->stderr;
    };
}

done_testing;
